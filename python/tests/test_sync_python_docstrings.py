"""Checks that Python stub docs follow the native extension."""

import ast
import importlib
import sys
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

with patch.object(
    sys, "path", [str(Path(__file__).resolve().parents[2] / "tools"), *sys.path]
):
    generator = importlib.import_module("sync_python_docstrings")


def test_sync_removes_stub_docstring_when_native_docstring_is_deleted():
    def price():
        pass

    declarations = ast.parse('def price() -> float:\n    """Old pricing docs."""\n')

    generator.sync_docstrings(declarations.body, SimpleNamespace(price=price))

    assert ast.unparse(declarations) == "def price() -> float:\n    ..."
