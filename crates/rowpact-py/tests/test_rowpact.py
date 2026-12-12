"""End-to-end tests for the native PyO3 `rowpact` Python extension (zero Pandas)."""

import json
import tempfile
from pathlib import Path

import rowpact

CONTRACT_YAML = """
version: 1
dataset: fintech_transactions
rules:
  amount_usd:
    type: f64
    nullable: false
    min: 0.0
  currency:
    type: string
    nullable: false
    enum: [USD, CLP, EUR]
  customer_note:
    type: string
    forbid_pii: [email, credit_card, cl_rut]
"""


def test_validate_str_detects_range_enum_and_pii_violations() -> None:
    csv_data = (
        "amount_usd,currency,customer_note\n"
        "42.50,USD,settled payment\n"
        "-10.0,ARS,contact ops@example.com RUT 12.345.678-5\n"
    )
    report = rowpact.validate_str(csv_data, CONTRACT_YAML, format="csv")
    assert report.dataset == "fintech_transactions"
    assert report.rows_scanned == 2
    assert not report.passed
    assert report.violation_count == 3
    assert report.violations_by_rule["Range"] == 1
    assert report.violations_by_rule["Enum"] == 1
    assert report.violations_by_rule["PiiLeak"] == 1
    assert "[FAIL]" in report.summary()

    parsed = json.loads(report.to_json())
    assert parsed["violation_count"] == 3


def test_validate_and_infer_files_round_trip() -> None:
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        data_file = root / "orders.jsonl"
        contract_file = root / "contract.yaml"
        data_file.write_text(
            '{"id": 1, "amount": 10.5, "note": "ok"}\n'
            '{"id": 2, "amount": 25.0, "note": "email ops@example.com"}\n',
            encoding="utf-8",
        )

        inferred = rowpact.infer(str(data_file))
        assert inferred.rows_scanned == 2
        assert "Email" in inferred.detected_pii["note"]

        contract_file.write_text(inferred.to_yaml(), encoding="utf-8")
        report = rowpact.validate(str(data_file), str(contract_file))
        assert report.passed
        assert report.rows_scanned == 2


def test_engine_version() -> None:
    assert isinstance(rowpact.engine_version(), str)
    assert len(rowpact.engine_version()) > 0


if __name__ == "__main__":
    test_validate_str_detects_range_enum_and_pii_violations()
    test_validate_and_infer_files_round_trip()
    test_engine_version()
    print("[PASS] all rowpact-py native Python tests succeeded")
