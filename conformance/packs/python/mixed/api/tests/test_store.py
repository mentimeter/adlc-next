from notes.store import summary


def test_short_text_stays() -> None:
    assert summary("abc", 5) == "abc"


def test_long_text_is_cut() -> None:
    assert summary("abcdef", 3) == "abc..."
