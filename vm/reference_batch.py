#!/usr/bin/env python3
"""Batch front end for the independent reference runtime.

Reads one JSON request per line on stdin (the same request `generated/reference.py` accepts) and writes one JSON line
per request: the reference observation, or {"reference_error": ...} when the oracle itself rejects the request. It is
an execution oracle only: it parses no image and verifies nothing.
"""
import importlib.util
import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from reference_runtime import run_request  # noqa: E402

spec = importlib.util.spec_from_file_location('khan_vm_generated_reference', HERE / 'generated/reference.py')
generated = importlib.util.module_from_spec(spec)
spec.loader.exec_module(generated)

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    try:
        result = run_request(json.loads(line), generated.DISPATCH, generated.SCHEMA_SHA256)
    except Exception as error:  # the oracle refused; the caller decides whether that is a failure
        result = {'reference_error': f'{type(error).__name__}: {error}'}
    sys.stdout.write(json.dumps(result, separators=(',', ':')) + '\n')
