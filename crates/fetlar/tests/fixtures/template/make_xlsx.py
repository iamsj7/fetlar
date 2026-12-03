# Builds the Excel templates the template tests use: `uv run --with xlsxwriter python make_xlsx.py`.
# Each is a small workbook with one feature next to a repeated row, so a test can check that the feature
# moved with the rows (the files are checked in; this script says how they were made).
import base64, io, xlsxwriter

PNG = base64.b64decode(
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="
)


def book(name):
    return xlsxwriter.Workbook(name)


# a note and a picture inside the repeated row, a note and a picture below it
wb = book("notes_pictures.xlsx")
s = wb.add_worksheet("S")
s.write("A1", "{{#r}}{{v}}")
s.write("B1", "{{/r}}")
s.write_comment("A1", "inside the loop")
s.insert_image("C1", "p.png", {"image_data": io.BytesIO(PNG), "x_scale": 10, "y_scale": 10})
s.write("A3", "after")
s.write_comment("B3", "below the loop")
s.insert_image("C3", "p.png", {"image_data": io.BytesIO(PNG), "x_scale": 10, "y_scale": 10})
wb.close()

# a sparkline and a 2010 data bar under the repeated row (their ranges live in extension lists)
wb = book("x14.xlsx")
s = wb.add_worksheet("S")
s.write("A1", "{{#r}}{{v}}")
s.write("B1", "{{/r}}")
s.write("A3", 5)
s.write("B3", 6)
s.write("C3", 7)
s.conditional_format("A3:C3", {"type": "data_bar", "data_bar_2010": True})
s.add_sparkline("D3", {"range": "S!A3:C3"})
wb.close()

# a table whose header is a placeholder, and a second placeholder header that collides with a plain one
wb = book("table_header.xlsx")
s = wb.add_worksheet("S")
s.add_table("A1:C2", {"name": "T", "columns": [{"header": "{{h1}}"}, {"header": "Val"}, {"header": "{{h2}}"}]})
s.write("A1", "{{h1}}")
s.write("C1", "{{h2}}")
s.write("A2", "{{#rows}}{{n}}")
s.write("B2", "{{v}}")
s.write("C2", "{{/rows}}")
wb.close()

# an array formula in the repeated row
wb = book("array.xlsx")
s = wb.add_worksheet("S")
s.write("A1", "{{#r}}{{v}}")
s.write_array_formula("B1:B1", "{=SUM(A1*2)}")
s.write("F1", "{{/r}}")
wb.close()

# rich text: bold "Dear " and a red placeholder
wb = book("rich.xlsx")
s = wb.add_worksheet("S")
bold = wb.add_format({"bold": True})
red = wb.add_format({"color": "red"})
s.write_rich_string("A1", bold, "Dear ", red, "{{name}}", " welcome")
wb.close()

# a placeholder in a header (not filled: it is reported), one in a cell (filled)
wb = book("header_footer.xlsx")
s = wb.add_worksheet("S")
s.write("A1", "{{t}}")
s.set_header("&CReport {{t}}")
wb.close()
