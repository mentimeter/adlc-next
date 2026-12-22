"""Zones that the module checks when it loads."""


def checked(table: dict[str, int]) -> dict[str, int]:
    if len(table) != 3:
        raise ValueError("three zones expected")
    return table


ZONES = checked({"north": 1, "south": 2, "island": 3})


def zone_fee(zone: str) -> int:
    return ZONES[zone] * 100
