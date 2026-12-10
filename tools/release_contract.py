"""Release contracts for the private-period release flow (P008-T04, P016-T03).

Validates the khan-owned release schemas with a small closed JSON-schema subset (the same subset and format
rules as infrastructure/src/contracts.mjs), freezes canonical bytes, and signs/verifies detached Ed25519
signatures with the OpenSSL command line. A signature binds exact bytes; the manifest describes bytes only.
The signer, its key custody and recovery are external gates (docs/spec/release-qualification.md): the
verifier trusts only a separately supplied trust store, never a key shipped beside the artifacts.
"""
from __future__ import annotations

import base64
import hashlib
import json
import os
import re
import subprocess
import tempfile
from datetime import datetime, timezone
from pathlib import Path

SCHEMA_DIR = Path(__file__).resolve().parents[1] / "schemas/v1"
MAX_BYTES = 8 * 1024 * 1024
ID = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$")
SHA256 = re.compile(r"^[a-f0-9]{64}$")


class ContractError(ValueError):
    pass


def sha256_hex(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def load_schemas() -> dict[str, dict]:
    result = {}
    for path in sorted(SCHEMA_DIR.glob("*.schema.json")):
        schema = json.loads(path.read_text(encoding="utf-8"))
        result[path.name.removesuffix(".schema.json")] = schema
    return result


SCHEMAS = load_schemas()


def safe_path(value: object) -> bool:
    return (isinstance(value, str) and 0 < len(value) <= 4096
            and not re.search(r"[\\:%?#\x00-\x20\x7f]", value) and not value.startswith("/")
            and all(part not in ("", ".", "..") for part in value.split("/"))
            and value.split("/")[0] not in ("evidence", "private", "keys", ".git"))


def utc_time(value: object) -> bool:
    if not isinstance(value, str) or not re.fullmatch(r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z", value):
        return False
    try:
        parsed = datetime.strptime(value, "%Y-%m-%dT%H:%M:%S.%fZ")
    except ValueError:
        return False
    return parsed.strftime("%Y-%m-%dT%H:%M:%S.") + f"{parsed.microsecond // 1000:03d}Z" == value


def _fail(path: str, message: str):
    raise ContractError(f"{path}: {message}")


def _check(schema: dict, value, path: str) -> None:
    if "anyOf" in schema:
        for option in schema["anyOf"]:
            try:
                _check(option, value, path)
                return
            except ContractError:
                continue
        _fail(path, "no allowed shape")
    if "const" in schema and (value != schema["const"] or type(value) is not type(schema["const"])):
        _fail(path, "unexpected constant")
    if "enum" in schema and value not in schema["enum"]:
        _fail(path, "unknown value")
    kind = schema.get("type")
    ok = {"null": value is None, "string": isinstance(value, str), "boolean": isinstance(value, bool),
          "integer": isinstance(value, int) and not isinstance(value, bool) and abs(value) <= 2 ** 53 - 1,
          "array": isinstance(value, list), "object": isinstance(value, dict), None: True}[kind]
    if not ok:
        _fail(path, f"expected {kind}")
    if kind == "string":
        if len(value) < schema.get("minLength", 0) or len(value) > schema.get("maxLength", 1 << 30):
            _fail(path, "invalid length")
        if "pattern" in schema and not re.search(schema["pattern"], value):
            _fail(path, "invalid pattern")
        fmt = schema.get("format")
        if fmt == "safe-path" and not safe_path(value):
            _fail(path, "unsafe path")
        if fmt == "utc-time" and not utc_time(value):
            _fail(path, "invalid UTC time (milliseconds required)")
        if fmt == "ed25519-signature":
            try:
                if not re.fullmatch(r"[A-Za-z0-9+/]{86}==", value) or base64.b64encode(base64.b64decode(value, validate=True)).decode() != value:
                    raise ValueError
            except ValueError:
                _fail(path, "invalid Ed25519 signature encoding")
    if kind == "integer" and not schema.get("minimum", -(2 ** 53)) <= value <= schema.get("maximum", 2 ** 53):
        _fail(path, "outside numeric range")
    if kind == "array":
        if not schema.get("minItems", 0) <= len(value) <= schema.get("maxItems", 1 << 30):
            _fail(path, "invalid item count")
        for index, item in enumerate(value):
            _check(schema["items"], item, f"{path}[{index}]")
    if kind == "object":
        for key in schema.get("required", []):
            if key not in value:
                _fail(path, f"missing {key}")
        for key, item in value.items():
            if key in ("__proto__", "constructor", "prototype"):
                _fail(path, "reserved key")
            child = schema.get("properties", {}).get(key)
            if child is not None:
                _check(child, item, f"{path}.{key}")
            elif schema.get("additionalProperties") is False:
                _fail(path, f"unknown field {key}")


def _unique(items: list, key: str, path: str) -> None:
    values = [item[key] for item in items]
    if len(set(values)) != len(values):
        _fail(path, f"duplicate {key}")


def validate_contract(value, expected_kind: str | None = None):
    if not isinstance(value, dict) or value.get("kind") not in SCHEMAS:
        _fail("$", "unknown contract kind")
    if expected_kind and value["kind"] != expected_kind:
        _fail("$.kind", f"expected {expected_kind}")
    _check(SCHEMAS[value["kind"]], value, "$")
    kind = value["kind"]
    if kind == "khan-docs-bundle":
        _unique(value["files"], "path", "$.files")
    if kind == "khan-example-report":
        _unique(value["examples"], "id", "$.examples")
        if value["status"] == "passed" and (not value["examples"] or any(e["status"] != "passed" for e in value["examples"])):
            _fail("$.status", "passing report requires passing examples")
    if kind == "khan-trust-store":
        _unique(value["keys"], "key_id", "$.keys")
        for key in value["keys"]:
            if key["not_before"] >= key["not_after"]:
                _fail("$.keys", "invalid validity window")
    if kind == "khan-release-manifest":
        _unique(value["targets"], "target_id", "$.targets")
        _unique(value["artifacts"], "object_key", "$.artifacts")
        _unique(value["claims"], "claim_id", "$.claims")
        docs, source = value["docs_bundle"], value["source"]
        if docs["compiler_commit"] != source["khan_commit"] or docs["language_version"] != source["language_version"]:
            _fail("$.docs_bundle", "source mismatch")
        for target in value["targets"]:
            if target["support_state"] == "qualified" and (
                    not target["qualification_summary_ref"] or not target["qualification_summary_digest"]
                    or value["qualification"]["open_release_blockers"] != 0):
                _fail("$.targets", "qualified state requires evidence and no blockers")
        target_ids = {t["target_id"] for t in value["targets"]}
        for artifact in value["artifacts"]:
            if artifact["target_id"] not in target_ids:
                _fail("$.artifacts", "unknown target")
            if artifact["object_key"] != f"releases/{value['release_id']}/{artifact['target_id']}/{artifact['name']}@sha256-{artifact['sha256']}":
                _fail("$.artifacts", "object path disagrees with identity")
        for claim in value["claims"]:
            if not any(t["target_id"] == claim["target_id"] and t["support_state"] == "qualified" for t in value["targets"]):
                _fail("$.claims", "positive claim needs qualified target")
    return value


def canonical_bytes(value) -> bytes:
    """Frozen contract bytes, identical to infrastructure freezeContract: compact JSON, UTF-8, one newline."""
    validate_contract(value)
    return (json.dumps(value, ensure_ascii=False, separators=(",", ":"), allow_nan=False) + "\n").encode("utf-8")


def parse_contract(data: bytes, kind: str | None = None):
    if len(data) > MAX_BYTES:
        _fail("$", "contract exceeds size limit")

    def pairs(items):
        result = {}
        for key, value in items:
            if key in result:
                raise ContractError(f"duplicate key {key}")
            result[key] = value
        return result
    try:
        value = json.loads(data.decode("utf-8"), object_pairs_hook=pairs)
    except (UnicodeDecodeError, ValueError) as error:
        raise ContractError(f"$: invalid JSON/UTF-8 ({error})") from error
    return validate_contract(value, kind)


# ---------------------------------------------------------------- Ed25519 through OpenSSL

def openssl_identity() -> dict:
    result = subprocess.run(["openssl", "version"], capture_output=True, text=True, check=True)
    return {"command": ["openssl", "version"], "output": result.stdout.strip()}


def _openssl(args: list[str], **kwargs) -> subprocess.CompletedProcess:
    return subprocess.run(["openssl", *args], capture_output=True, **kwargs)


def generate_keypair(private_path: Path, public_path: Path) -> None:
    """Writes a new Ed25519 key pair. The private key file is created exclusively with mode 0600."""
    if private_path.exists() or public_path.exists():
        raise ContractError("refusing to overwrite an existing key")
    private_path.parent.mkdir(parents=True, exist_ok=True)
    result = _openssl(["genpkey", "-algorithm", "ed25519"])
    if result.returncode != 0:
        raise ContractError("openssl could not generate an Ed25519 key")
    fd = os.open(private_path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(fd, "wb") as stream:
        stream.write(result.stdout)
    public = _openssl(["pkey", "-pubout", "-in", str(private_path)])
    if public.returncode != 0:
        raise ContractError("openssl could not derive the public key")
    public_path.write_bytes(public.stdout)


def _sign_raw(data: bytes, private_path: Path) -> bytes:
    with tempfile.TemporaryDirectory() as scratch:
        message = Path(scratch, "m")
        message.write_bytes(data)
        result = _openssl(["pkeyutl", "-sign", "-inkey", str(private_path), "-rawin", "-in", str(message)])
    if result.returncode != 0 or len(result.stdout) != 64:
        raise ContractError("signing failed (key must be an Ed25519 private key)")
    return result.stdout


def _verify_raw(data: bytes, signature: bytes, public_pem: str) -> bool:
    with tempfile.TemporaryDirectory() as scratch:
        message, sig, key = Path(scratch, "m"), Path(scratch, "s"), Path(scratch, "k")
        message.write_bytes(data)
        sig.write_bytes(signature)
        key.write_text(public_pem)
        result = _openssl(["pkeyutl", "-verify", "-pubin", "-inkey", str(key), "-rawin", "-in", str(message), "-sigfile", str(sig)])
    return result.returncode == 0


def sign_detached(data: bytes, *, key_id: str, role: str, private_path: Path) -> dict:
    envelope = {"schema_version": 1, "kind": "khan-detached-signature", "algorithm": "Ed25519", "key_id": key_id, "role": role,
                "payload_sha256": sha256_hex(data), "signature_base64": base64.b64encode(_sign_raw(data, private_path)).decode()}
    return validate_contract(envelope)


def public_key_fingerprint(pem: str) -> str:
    result = _openssl(["pkey", "-pubin", "-outform", "DER"], input=pem.encode())
    if result.returncode != 0:
        raise ContractError("invalid trusted public key")
    return result.stdout.hex()


def verify_detached(data: bytes, envelope: dict, trust: dict, expected_role: str, *, now: datetime | None = None) -> dict:
    """Same decision procedure as infrastructure verifyDetached: role, key identity, validity window, digest, signature."""
    now = now or datetime.now(timezone.utc)
    validate_contract(envelope, "khan-detached-signature")
    validate_contract(trust, "khan-trust-store")
    if envelope["role"] != expected_role:
        raise ContractError("unexpected signature role")
    seen = set()
    for key in trust["keys"]:
        fingerprint = public_key_fingerprint(key["public_key_pem"])
        if fingerprint in seen:
            raise ContractError("trust keys must be separate; public key reused")
        seen.add(fingerprint)
    entry = next((k for k in trust["keys"] if k["key_id"] == envelope["key_id"]), None)
    if entry is None or entry["role"] != expected_role:
        raise ContractError("unknown trust key or wrong role")
    parse = lambda text: datetime.strptime(text, "%Y-%m-%dT%H:%M:%S.%fZ").replace(tzinfo=timezone.utc)
    if entry["revoked"] or now < parse(entry["not_before"]) or now >= parse(entry["not_after"]):
        raise ContractError("trust key revoked or outside validity window")
    if sha256_hex(data) != envelope["payload_sha256"]:
        raise ContractError("payload digest mismatch")
    if not _verify_raw(data, base64.b64decode(envelope["signature_base64"]), entry["public_key_pem"]):
        raise ContractError("invalid signature")
    return {"key_id": entry["key_id"], "role": entry["role"], "payload_sha256": envelope["payload_sha256"]}


def trust_store_for(public_path: Path, *, key_id: str, role: str, not_before: str, not_after: str) -> dict:
    return validate_contract({"schema_version": 1, "kind": "khan-trust-store", "keys": [{
        "key_id": key_id, "role": role, "public_key_pem": public_path.read_text(), "revoked": False,
        "not_before": not_before, "not_after": not_after}]})
