def has(problems, path, kw):
    return any(p.path == path and kw in p.message for p in problems)


def lit(root):
    return root / "literature" / "computing" / "2017-vaswani-attention.md"


def know(root):
    return root / "knowledge" / "computing" / "attention-replaces-recurrence.md"


def edit(path, old, new):
    text = path.read_text(encoding="utf-8")
    assert old in text
    path.write_text(text.replace(old, new), encoding="utf-8")
