"""Synthetic logic shared with the other packs' mutation fixtures."""


def fee(weight_kg: int, express: bool) -> int:
    if weight_kg > 30:
        return 9900

    base = 800 if weight_kg > 2 else 500
    return base * 2 if express else base


def needs_signature(value_cents: int, trusted: bool) -> bool:
    return not trusted and value_cents >= 20000
