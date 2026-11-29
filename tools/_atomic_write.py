"""Publish generated text with a same-directory atomic replacement."""

import shutil
import tempfile
from contextlib import contextmanager, suppress
from pathlib import Path


@contextmanager
def atomic_text_writer(path):
    """Publish streamed text only after the write succeeds."""
    temporary = None
    try:
        with tempfile.NamedTemporaryFile(
            mode="w", encoding="utf-8", dir=path.parent, delete=False
        ) as output:
            temporary = Path(output.name)
            yield output
        with suppress(FileNotFoundError):
            shutil.copymode(path, temporary)
        temporary.replace(path)
    finally:
        if temporary is not None:
            temporary.unlink(missing_ok=True)


def write_text_atomically(path, text):
    with atomic_text_writer(path.resolve()) as output:
        output.write(text)
