from shipping.zones.rates import FREE_FROM, fee


def test_home_fee() -> None:
    assert fee("home", 100) == 500


def test_abroad_fee() -> None:
    assert fee("abroad", 100) == 1500


def test_free_from_the_limit() -> None:
    assert fee("abroad", FREE_FROM) == 0
