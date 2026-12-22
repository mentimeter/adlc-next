from greet.core import greet


def test_greets_a_name() -> None:
    assert greet("Ada") == "Hello, Ada"


def test_greets_everyone() -> None:
    assert greet("") == "Hello, everyone"
