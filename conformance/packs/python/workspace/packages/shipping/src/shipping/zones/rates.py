FREE_FROM = 5000


def fee(zone: str, amount: int) -> int:
    """The shipping fee in cents. An order of FREE_FROM cents or more ships for free."""
    if amount >= FREE_FROM:
        return 0
    if zone == "home":
        return 500
    return 1500
