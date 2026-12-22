from shipping.fees import fee, needs_signature


def test_calls_shipping_without_checking_its_results() -> None:
    fee(1, False)
    needs_signature(20000, False)
