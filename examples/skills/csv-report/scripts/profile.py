#!/usr/bin/env python3
"""Profile a CSV file: its delimiter, row count, and what each column holds, as JSON."""
import csv
import json
import sys
from collections import Counter
from datetime import datetime

DATE_FORMATS = ("%Y-%m-%d", "%d.%m.%Y", "%m/%d/%Y", "%d/%m/%Y", "%Y-%m-%dT%H:%M:%S", "%Y-%m-%d %H:%M:%S")


def number(cell):
    text = cell.strip().replace(" ", "").replace(" ", "")
    if not text:
        return None
    if text.count(",") == 1 and "." not in text:
        text = text.replace(",", ".")
    else:
        text = text.replace(",", "")
    try:
        return float(text)
    except ValueError:
        return None


def is_date(cell):
    for fmt in DATE_FORMATS:
        try:
            datetime.strptime(cell.strip(), fmt)
            return True
        except ValueError:
            pass
    return False


def profile(path):
    with open(path, newline="", encoding="utf-8-sig", errors="replace") as f:
        sample = f.read(64 * 1024)
        f.seek(0)
        try:
            dialect = csv.Sniffer().sniff(sample, delimiters=",;\t|")
        except csv.Error:
            dialect = csv.excel
        rows = list(csv.reader(f, dialect))
    if not rows:
        return {"rows": 0, "columns": []}
    header, body = rows[0], rows[1:]
    columns = []
    for i, name in enumerate(header):
        cells = [r[i] if i < len(r) else "" for r in body]
        filled = [c for c in cells if c.strip()]
        numbers = [n for n in (number(c) for c in filled) if n is not None]
        column = {"name": name, "empty": len(cells) - len(filled)}
        if filled and len(numbers) >= 0.9 * len(filled):
            column.update(type="number", min=min(numbers), max=max(numbers),
                          mean=round(sum(numbers) / len(numbers), 4), total=round(sum(numbers), 4))
        elif filled and sum(is_date(c) for c in filled[:200]) >= 0.9 * min(len(filled), 200):
            column.update(type="date", first=filled[0].strip(), last=filled[-1].strip())
        else:
            common = Counter(c.strip() for c in filled).most_common(5)
            column.update(type="text", distinct=len(set(filled)), most_common=common)
        columns.append(column)
    return {"delimiter": dialect.delimiter, "rows": len(body), "columns": columns}


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit("usage: profile.py <file.csv>")
    try:
        print(json.dumps(profile(sys.argv[1]), ensure_ascii=False, indent=1))
    except OSError as e:
        sys.exit(str(e))
