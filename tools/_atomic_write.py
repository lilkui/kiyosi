"""Publish generated text with a same-directory atomic replacement."""

import shutil
import tempfile
from contextlib import suppress
from pathlib import Path


def write_text_atomically(path, text):
    path = path.resolve()
    temporary = None
    try:
        with tempfile.NamedTemporaryFile(
            mode="w", encoding="utf-8", dir=path.parent, delete=False
        ) as output:
            temporary = Path(output.name)
            output.write(text)
        with suppress(FileNotFoundError):
            shutil.copymode(path, temporary)
        temporary.replace(path)
    finally:
        if temporary is not None:
            temporary.unlink(missing_ok=True)
