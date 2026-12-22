def summary(text: str, limit: int) -> str:
    """The first `limit` characters of `text`, with an ellipsis when it is longer."""
    if len(text) <= limit:
        return text
    return text[:limit] + "..."
