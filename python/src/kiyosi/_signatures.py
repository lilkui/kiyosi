"""Expose Rust-derived defaults through Python signature introspection."""

from functools import wraps
from inspect import Signature, isclass, signature
from types import ModuleType
from typing import Any


def _with_defaults(original: Signature, defaults: dict[str, Any]) -> Signature:
    return original.replace(
        parameters=[
            parameter.replace(default=defaults[name])
            if parameter.default is Ellipsis and name in defaults
            else parameter
            for name, parameter in original.parameters.items()
        ]
    )


def _wrap(callable: Any, resolved: Signature) -> Any:
    # Native functions/descriptors cannot carry __signature__; preserve their validation.
    @wraps(callable)
    def call(*args: Any, **kwargs: Any) -> Any:
        return callable(*args, **kwargs)

    call.__dict__["__signature__"] = resolved
    return call


def install(native: ModuleType) -> None:
    defaults_by_name = dict(native._signature_defaults)
    for name, value in vars(native).items():
        if isclass(value) and name.endswith("Engine"):
            instance = value()
            defaults_by_name[name] = {
                field: getattr(instance, field) for field in value._STATE_FIELDS
            }
    for name, defaults in defaults_by_name.items():
        class_name, _, attribute = name.rpartition(".")
        owner = getattr(native, class_name) if class_name else native
        value = getattr(owner, attribute)
        original = signature(value)
        resolved = _with_defaults(original, defaults)
        if isclass(value):
            value.__signature__ = resolved
        else:
            if resolved != original:
                value = _wrap(value, resolved)
            setattr(owner, attribute, staticmethod(value) if class_name else value)
