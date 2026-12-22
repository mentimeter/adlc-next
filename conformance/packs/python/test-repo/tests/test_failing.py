from shipping.fees import fee


def test_fee_is_free() -> None:
    assert fee(1, False) == 0
