from billing.invoice import total
from shipping.zones.rates import fee


def test_checkout_adds_the_shipping_fee(currency: str) -> None:
    assert currency == "EUR"
    assert total([1000], fee("home", 1000)) == 1500
