"""Installed built-ins. Each package owns its profile list and renderer."""

from . import huawei

# The same package name selects the renderer, input list and cache receipt.
BUILTINS = {package.__name__.rsplit(".", 1)[-1]: package for package in (huawei,)}
