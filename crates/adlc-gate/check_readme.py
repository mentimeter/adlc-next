from pathlib import Path

text = " ".join(Path(__file__).with_name("README.md").read_text().lower().split())
assert "git patch-id --verbatim" in text
assert "git patch-id --verbatim` requires git 2.39 or later" in text
assert "upgrade git to 2.39 or later, then retry verify" in text
