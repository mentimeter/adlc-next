"""Fixtures that every test of the workspace can use."""

import pytest


@pytest.fixture
def currency() -> str:
    return "EUR"
