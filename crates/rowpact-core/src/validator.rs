//! Compiled per-column rule evaluators and streaming validation state machine.

use std::collections::{BTreeMap, HashMap, HashSet};

use regex::Regex;

use crate::contract::{ColumnRule, DataContract, DataType, PiiKind, ValidationConfig};
use crate::error::{Result, RowpactError};
use crate::pii::detect_first_pii;
use crate::report::{ColumnProfile, RuleKind, ValidationReport, ViolationSample};
use crate::stats::{BoundedUniqueTracker, UniqueOutcome, WelfordStats};

/// Compiled, allocation-light state for evaluating one column across a stream.
struct ColumnState {
    name: String,
    rule: ColumnRule,
    compiled_regex: Option<Regex>,
    allowed_set: Option<HashSet<String>>,
    stats: WelfordStats,
    unique_tracker: Option<BoundedUniqueTracker>,
    profile_distinct: BoundedUniqueTracker,
    total_count: u64,
    null_count: u64,
    violation_count: u64,
    pii_hits: BTreeMap<PiiKind, u64>,
}

impl ColumnState {
    fn compile(name: String, rule: ColumnRule, config: ValidationConfig) -> Result<Self> {
        let compiled_regex = match &rule.regex {
            Some(pattern) => {
                let re = Regex::new(pattern).map_err(|source| RowpactError::InvalidRegex {
                    column: name.clone(),
                    source,
                })?;
                Some(re)
            }
            None => None,
        };

        let allowed_set = rule
            .allowed_values
            .as_ref()
            .map(|vals| vals.iter().cloned().collect::<HashSet<_>>());

        let unique_tracker = rule
            .unique
            .then(|| BoundedUniqueTracker::new(config.max_unique_keys));

        Ok(Self {
            name,
            rule,
            compiled_regex,
            allowed_set,
            stats: WelfordStats::new(),
            unique_tracker,
            profile_distinct: BoundedUniqueTracker::new(config.max_profile_distinct),
            total_count: 0,
            null_count: 0,
            violation_count: 0,
            pii_hits: BTreeMap::new(),
        })
    }

    fn into_profile(self) -> ColumnProfile {
        let (distinct_tracked, uniqueness_truncated) = match self.unique_tracker {
            Some(ref tracker) => (tracker.len(), tracker.is_saturated()),
            None => (self.profile_distinct.len(), false),
        };
        ColumnProfile {
            name: self.name,
            expected_type: self.rule.data_type,
            total_count: self.total_count,
            null_count: self.null_count,
            violation_count: self.violation_count,
            min: self.stats.min(),
            max: self.stats.max(),
            mean: self.stats.mean(),
            std_dev: self.stats.std_dev(),
            distinct_tracked,
            uniqueness_truncated,
            pii_hits: self.pii_hits,
        }
    }
}

/// Streaming stateful validator shared by CSV, JSONL, and future columnar readers.
pub struct StreamingValidator {
    dataset: String,
    strict_columns: bool,
    config: ValidationConfig,
    columns: Vec<ColumnState>,
    name_to_index: HashMap<String, usize>,
    rows_scanned: u64,
    violation_count: u64,
    violations_by_rule: BTreeMap<RuleKind, u64>,
    missing_columns: Vec<String>,
    unexpected_columns: Vec<String>,
    unexpected_seen: HashSet<String>,
    samples: Vec<ViolationSample>,
    samples_truncated: bool,
}

impl StreamingValidator {
    /// Compiles a [`DataContract`] into a ready-to-stream validator.
    ///
    /// # Errors
    ///
    /// Returns [`RowpactError::InvalidContract`] or [`RowpactError::InvalidRegex`] if the
    /// contract cannot be compiled.
    pub fn new(contract: &DataContract, config: ValidationConfig) -> Result<Self> {
        contract.validate_semantics()?;

        let mut columns = Vec::with_capacity(contract.rules.len());
        let mut name_to_index = HashMap::with_capacity(contract.rules.len());

        for (idx, (name, rule)) in contract.rules.iter().enumerate() {
            columns.push(ColumnState::compile(name.clone(), rule.clone(), config)?);
            name_to_index.insert(name.clone(), idx);
        }

        Ok(Self {
            dataset: contract.dataset.clone(),
            strict_columns: contract.strict_columns,
            config,
            columns,
            name_to_index,
            rows_scanned: 0,
            violation_count: 0,
            violations_by_rule: BTreeMap::new(),
            missing_columns: Vec::new(),
            unexpected_columns: Vec::new(),
            unexpected_seen: HashSet::new(),
            samples: Vec::new(),
            samples_truncated: false,
        })
    }

    /// Registers tabular header names and returns a positional mapping from CSV column index
    /// to internal validator column index (`None` for columns not governed by a rule).
    pub fn bind_headers(&mut self, headers: &[&str]) -> Vec<Option<usize>> {
        let mut present = vec![false; self.columns.len()];
        let mut mapping = Vec::with_capacity(headers.len());

        for &header in headers {
            if let Some(&idx) = self.name_to_index.get(header) {
                present[idx] = true;
                mapping.push(Some(idx));
            } else {
                if self.strict_columns {
                    self.record_unexpected_column(header, 0);
                }
                mapping.push(None);
            }
        }

        for (idx, is_present) in present.into_iter().enumerate() {
            if !is_present {
                let col_name = self.columns[idx].name.clone();
                self.missing_columns.push(col_name.clone());
                self.columns[idx].violation_count += 1;
                self.record_violation(
                    0,
                    &col_name,
                    RuleKind::MissingColumn,
                    format!("declared column '{col_name}' is missing from header"),
                );
            }
        }

        mapping
    }

    /// Looks up the internal column index by name (used by key-oriented formats like JSONL).
    #[must_use]
    pub fn column_index(&self, name: &str) -> Option<usize> {
        self.name_to_index.get(name).copied()
    }

    /// Number of rules declared in the compiled contract.
    #[must_use]
    pub fn column_count(&self) -> usize {
        self.columns.len()
    }

    /// Returns `true` when extra undeclared columns should trigger [`RuleKind::UnexpectedColumn`].
    #[must_use]
    pub const fn is_strict_columns(&self) -> bool {
        self.strict_columns
    }

    /// Increments the scanned-row counter and returns the new 1-based row number.
    pub const fn next_row(&mut self) -> u64 {
        self.rows_scanned += 1;
        self.rows_scanned
    }

    /// Records a malformed input record (e.g. broken JSONL line).
    pub fn record_malformed_row(&mut self, row: u64, message: impl Into<String>) {
        self.record_violation(row, "<row>", RuleKind::MalformedRow, message.into());
    }

    /// Records an undeclared column observed while `strict_columns: true` (deduplicated).
    pub fn record_unexpected_column(&mut self, column: &str, row: u64) {
        if self.unexpected_seen.insert(column.to_string()) {
            self.unexpected_columns.push(column.to_string());
            self.record_violation(
                row,
                column,
                RuleKind::UnexpectedColumn,
                format!("unexpected column '{column}' not declared in strict contract"),
            );
        }
    }

    /// Evaluates a raw byte slice (from CSV) against the column at `col_idx`.
    /// Empty slices are treated as null.
    pub fn validate_raw_bytes(&mut self, col_idx: usize, raw: &[u8], row: u64) {
        if raw.is_empty() {
            self.validate_null(col_idx, row);
            return;
        }
        if let Ok(text) = std::str::from_utf8(raw) {
            self.validate_text(col_idx, text, row);
        } else {
            let col_name = {
                let col = &mut self.columns[col_idx];
                col.total_count += 1;
                col.violation_count += 1;
                col.name.clone()
            };
            self.record_violation(
                row,
                &col_name,
                RuleKind::TypeMismatch,
                "field contains invalid UTF-8 bytes".to_string(),
            );
        }
    }

    /// Evaluates an explicit null or missing cell for the column at `col_idx`.
    pub fn validate_null(&mut self, col_idx: usize, row: u64) {
        let (violated, col_name) = {
            let col = &mut self.columns[col_idx];
            col.total_count += 1;
            col.null_count += 1;
            if col.rule.nullable {
                (false, String::new())
            } else {
                col.violation_count += 1;
                (true, col.name.clone())
            }
        };

        if violated {
            self.record_violation(
                row,
                &col_name,
                RuleKind::Nullability,
                "null or empty value in non-nullable column".to_string(),
            );
        }
    }

    /// Evaluates a non-null UTF-8 textual field against all compiled rules for `col_idx`.
    pub fn validate_text(&mut self, col_idx: usize, raw_text: &str, row: u64) {
        let text = raw_text.trim();
        if text.is_empty() {
            self.validate_null(col_idx, row);
            return;
        }

        let warmup = self.config.outlier_warmup_rows;
        let mut pending: Vec<(RuleKind, String)> = Vec::new();
        let col_name: String;

        {
            let col = &mut self.columns[col_idx];
            col.total_count += 1;
            col_name = col.name.clone();

            // 1. Strict type check (and numeric extraction when applicable).
            let numeric_value = match parse_value(text, col.rule.data_type) {
                ParsedValue::ValidNumeric(v) => Some(v),
                ParsedValue::ValidNonNumeric => None,
                ParsedValue::Invalid => {
                    pending.push((
                        RuleKind::TypeMismatch,
                        format!(
                            "value '{}' is not a valid {:?}",
                            truncate_for_msg(text),
                            col.rule.data_type
                        ),
                    ));
                    None
                }
            };

            // 2. Numeric bounds and streaming Welford outlier detection.
            if let Some(num) = numeric_value {
                evaluate_numeric_rules(col, num, warmup, &mut pending);
            }

            // 3. Enum domain check.
            if let Some(allowed) = &col.allowed_set
                && !allowed.contains(text)
            {
                pending.push((
                    RuleKind::Enum,
                    format!(
                        "value '{}' is not in allowed enum set",
                        truncate_for_msg(text)
                    ),
                ));
            }

            // 4. Compiled regex check.
            if let Some(re) = &col.compiled_regex
                && !re.is_match(text)
            {
                pending.push((
                    RuleKind::Regex,
                    format!(
                        "value '{}' failed required regex pattern",
                        truncate_for_msg(text)
                    ),
                ));
            }

            // 5. Bounded uniqueness / distinct tracking.
            if let Some(tracker) = &mut col.unique_tracker {
                if tracker.observe(text.as_bytes()) == UniqueOutcome::Duplicate {
                    pending.push((
                        RuleKind::Uniqueness,
                        format!("duplicate value '{}'", truncate_for_msg(text)),
                    ));
                }
            } else {
                let _ = col.profile_distinct.observe(text.as_bytes());
            }

            // 6. Compiled PII scan.
            if !col.rule.forbid_pii.is_empty()
                && let Some(kind) = detect_first_pii(text, &col.rule.forbid_pii)
            {
                *col.pii_hits.entry(kind).or_insert(0) += 1;
                pending.push((
                    RuleKind::PiiLeak,
                    format!("detected forbidden PII ({kind:?})"),
                ));
            }

            if !pending.is_empty() {
                col.violation_count += pending.len() as u64;
            }
        }

        for (rule, msg) in pending {
            self.record_violation(row, &col_name, rule, msg);
        }
    }

    /// Consumes the validator and builds the final [`ValidationReport`].
    #[must_use]
    pub fn finish(self, bytes_processed: u64) -> ValidationReport {
        let mut columns = BTreeMap::new();
        for col in self.columns {
            let profile = col.into_profile();
            columns.insert(profile.name.clone(), profile);
        }

        ValidationReport {
            dataset: self.dataset,
            rows_scanned: self.rows_scanned,
            bytes_processed,
            violation_count: self.violation_count,
            violations_by_rule: self.violations_by_rule,
            missing_columns: self.missing_columns,
            unexpected_columns: self.unexpected_columns,
            columns,
            samples: self.samples,
            samples_truncated: self.samples_truncated,
        }
    }

    fn record_violation(&mut self, row: u64, column: &str, rule: RuleKind, message: String) {
        self.violation_count += 1;
        *self.violations_by_rule.entry(rule).or_insert(0) += 1;
        if self.samples.len() < self.config.max_violation_samples {
            self.samples.push(ViolationSample {
                row,
                column: column.to_string(),
                rule,
                message,
            });
        } else {
            self.samples_truncated = true;
        }
    }
}

enum ParsedValue {
    ValidNumeric(f64),
    ValidNonNumeric,
    Invalid,
}

fn evaluate_numeric_rules(
    col: &mut ColumnState,
    num: f64,
    warmup: u64,
    pending: &mut Vec<(RuleKind, String)>,
) {
    if let Some(min) = col.rule.min
        && num < min
    {
        pending.push((
            RuleKind::Range,
            format!("value {num} is below minimum {min}"),
        ));
    }
    if let Some(max) = col.rule.max
        && num > max
    {
        pending.push((
            RuleKind::Range,
            format!("value {num} exceeds maximum {max}"),
        ));
    }

    let mut is_outlier = false;
    if let Some(threshold) = col.rule.outlier_zscore
        && let Some(z) = col.stats.z_score_against_current(num, warmup)
        && z > threshold
    {
        is_outlier = true;
        pending.push((
            RuleKind::Outlier,
            format!("value {num} has z-score {z:.2} exceeding threshold {threshold}"),
        ));
    }
    // Fold non-outlier values into running distribution so single spikes do not skew variance.
    if !is_outlier {
        col.stats.update(num);
    }
}

#[allow(clippy::cast_precision_loss)]
fn parse_value(text: &str, data_type: DataType) -> ParsedValue {
    match data_type {
        DataType::I64 => text.parse::<i64>().map_or(ParsedValue::Invalid, |n| {
            ParsedValue::ValidNumeric(n as f64)
        }),
        DataType::F64 => text
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .map_or(ParsedValue::Invalid, ParsedValue::ValidNumeric),
        DataType::Bool => {
            if matches!(
                text,
                "true" | "false" | "TRUE" | "FALSE" | "True" | "False" | "1" | "0"
            ) {
                ParsedValue::ValidNonNumeric
            } else {
                ParsedValue::Invalid
            }
        }
        DataType::String => ParsedValue::ValidNonNumeric,
        DataType::Uuid => {
            if is_valid_uuid(text) {
                ParsedValue::ValidNonNumeric
            } else {
                ParsedValue::Invalid
            }
        }
        DataType::Date => {
            if is_valid_iso_date(text) {
                ParsedValue::ValidNonNumeric
            } else {
                ParsedValue::Invalid
            }
        }
        DataType::Timestamp => {
            if is_valid_iso_timestamp(text) {
                ParsedValue::ValidNonNumeric
            } else {
                ParsedValue::Invalid
            }
        }
    }
}

/// Validates a canonical hyphenated UUID (`8-4-4-4-12` ASCII hex digits) with zero allocations.
#[must_use]
pub fn is_valid_uuid(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    for (idx, &b) in bytes.iter().enumerate() {
        if matches!(idx, 8 | 13 | 18 | 23) {
            if b != b'-' {
                return false;
            }
        } else if !b.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}

/// Validates an ISO-8601 calendar date (`YYYY-MM-DD`) including leap-year day bounds.
#[must_use]
pub fn is_valid_iso_date(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    let (Some(year), Some(month), Some(day)) = (
        parse_u32_ascii(&bytes[0..4]),
        parse_u32_ascii(&bytes[5..7]),
        parse_u32_ascii(&bytes[8..10]),
    ) else {
        return false;
    };
    if !(1..=12).contains(&month) || day == 0 {
        return false;
    }
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            let is_leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
            if is_leap { 29 } else { 28 }
        }
        _ => return false,
    };
    day <= max_day
}

/// Validates an ISO-8601 timestamp (`YYYY-MM-DD[T ]HH:MM:SS[.frac][Z|+-HH:MM]`).
#[must_use]
pub fn is_valid_iso_timestamp(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.len() < 19 || !is_valid_iso_date(&text[..10]) {
        return false;
    }
    if bytes[10] != b'T' && bytes[10] != b't' && bytes[10] != b' ' {
        return false;
    }
    if bytes[13] != b':' || bytes[16] != b':' {
        return false;
    }
    let (Some(hour), Some(minute), Some(second)) = (
        parse_u32_ascii(&bytes[11..13]),
        parse_u32_ascii(&bytes[14..16]),
        parse_u32_ascii(&bytes[17..19]),
    ) else {
        return false;
    };
    if hour > 23 || minute > 59 || second > 60 {
        return false;
    }

    let mut pos = 19;
    if pos < bytes.len() && bytes[pos] == b'.' {
        pos += 1;
        let frac_start = pos;
        while pos < bytes.len() && bytes[pos].is_ascii_digit() {
            pos += 1;
        }
        if pos == frac_start {
            return false;
        }
    }

    if pos == bytes.len() {
        return true;
    }

    if bytes[pos] == b'Z' || bytes[pos] == b'z' {
        return pos + 1 == bytes.len();
    }

    if (bytes[pos] == b'+' || bytes[pos] == b'-')
        && pos + 6 == bytes.len()
        && bytes[pos + 3] == b':'
    {
        let (Some(tz_h), Some(tz_m)) = (
            parse_u32_ascii(&bytes[pos + 1..pos + 3]),
            parse_u32_ascii(&bytes[pos + 4..pos + 6]),
        ) else {
            return false;
        };
        return tz_h <= 23 && tz_m <= 59;
    }

    false
}

fn parse_u32_ascii(bytes: &[u8]) -> Option<u32> {
    if bytes.is_empty() {
        return None;
    }
    let mut acc: u32 = 0;
    for &b in bytes {
        if !b.is_ascii_digit() {
            return None;
        }
        acc = acc.checked_mul(10)?.checked_add(u32::from(b - b'0'))?;
    }
    Some(acc)
}

fn truncate_for_msg(text: &str) -> String {
    const MAX_CHARS: usize = 40;
    if text.chars().count() <= MAX_CHARS {
        text.to_string()
    } else {
        let prefix: String = text.chars().take(MAX_CHARS).collect();
        format!("{prefix}...")
    }
}

#[cfg(test)]
mod tests {
    use super::{is_valid_iso_date, is_valid_iso_timestamp, is_valid_uuid};

    #[test]
    fn validates_uuid_date_and_timestamp_strictly() {
        assert!(is_valid_uuid("550e8400-e29b-41d4-a716-446655440000"));
        assert!(!is_valid_uuid("550e8400-e29b-41d4-a716-44665544000z"));
        assert!(!is_valid_uuid("not-a-uuid"));

        assert!(is_valid_iso_date("2024-02-29"));
        assert!(!is_valid_iso_date("2025-02-29"));
        assert!(!is_valid_iso_date("2026-13-01"));

        assert!(is_valid_iso_timestamp("2026-12-12T02:30:41Z"));
        assert!(is_valid_iso_timestamp("2026-12-12T02:30:41.123-03:00"));
        assert!(is_valid_iso_timestamp("2026-12-12 02:30:41"));
        assert!(!is_valid_iso_timestamp("2026-12-12T25:00:00Z"));
    }
}
