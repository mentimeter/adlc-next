import pytest

from shipping.fees import fee, needs_signature


@pytest.mark.parametrize(
    ("weight", "standard", "express"),
    [(0, 500, 1000), (1, 500, 1000), (2, 500, 1000), (3, 800, 1600), (30, 800, 1600), (31, 9900, 9900)],
)
def test_shipping_boundaries_and_express_multiplier(weight: int, standard: int, express: int) -> None:
    assert fee(weight, False) == standard
    assert fee(weight, True) == express


@pytest.mark.parametrize("value", [0, 19999, 20000, 20001])
def test_signature_boundary_and_trusted_receiver(value: int) -> None:
    assert needs_signature(value, False) is (value >= 20000)
    assert needs_signature(value, True) is False
