def total(lines: list[int], shipping: int) -> int:
    """The total of the invoice lines and the shipping fee, in cents."""
    return sum(lines) + shipping


def discount(amount: int, loyal: bool) -> int:
    """A loyal customer gets 10 percent off an amount of 1000 cents or more."""
    if loyal and amount >= 1000:
        return amount // 10
    return 0
