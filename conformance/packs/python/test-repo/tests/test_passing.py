from shipping.fees import fee


def test_light_parcel_costs_the_base_fee() -> None:
    assert fee(1, False) == 500
