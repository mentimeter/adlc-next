def greet(name: str) -> str:
    """A greeting for `name`, or for everyone when the name is empty."""
    if not name:
        return "Hello, everyone"
    return f"Hello, {name}"
