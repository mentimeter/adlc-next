import pytest

from billing.invoice import discount, total


def test_total_adds_the_lines_and_the_fee(lines: list[int]) -> None:
    assert total(lines, 500) == 1500


@pytest.mark.parametrize(
    ("amount", "loyal", "expected"),
    [(1000, True, 100), (999, True, 0), (1000, False, 0)],
)
def test_discount(amount: int, loyal: bool, expected: int) -> None:
    assert discount(amount, loyal) == expected
