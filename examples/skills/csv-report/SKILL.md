---
name: csv-report
description: Turn a CSV file into a short written report with a chart, as a PDF. Use when the user
  attaches or names a CSV (a spreadsheet export, a bank statement, sensor readings) and asks what
  is in it, for a summary or for a report.
license: Apache-2.0
metadata:
  version: "1.0.0"
  author: cedar
---

# CSV report

1. Profile the file first, so the report rests on the data rather than on a guess:

   ```
   python3 /home/agent/skills/csv-report/scripts/profile.py <file.csv>
   ```

   It prints JSON: the delimiter, the row count, and per column its type (`number`, `date` or
   `text`), how many cells are empty, and for numbers the minimum, maximum, mean and total, for
   text the most common values. Read it before anything else.
2. Decide what the report answers. Use the user's question when there is one; otherwise the two
   or three things a reader of this kind of file wants first (totals and the largest items for
   money, the trend for readings over time).
3. Compute those figures with `run_python` on the file itself, never from the profile's rounded
   numbers, and draw at most one chart with `generate_chart`: a line for values over time, bars
   for a comparison of categories.
4. Write the report with `generate_pdf`, laid out as `references/layout.md` says, and name the
   file after the CSV (`sales.csv` becomes `sales-report.pdf`).
5. In your answer, give the two or three findings in plain sentences and name the PDF. Say how
   many rows had empty or unreadable cells if any were left out of a figure.
