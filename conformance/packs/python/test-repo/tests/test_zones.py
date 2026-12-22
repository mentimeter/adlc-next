from shipping.zones import zone_fee


def test_zone_fees() -> None:
    assert zone_fee("north") == 100
    assert zone_fee("island") == 300
