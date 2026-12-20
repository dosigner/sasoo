from pathlib import Path

from reportlab.lib.pagesizes import letter
from reportlab.pdfgen import canvas


output = Path(__file__).with_name("superscript-two-column.pdf")
pdf = canvas.Canvas(str(output), pagesize=letter, invariant=1)
pdf.setFont("Times-Roman", 10)
for x in (72, 320):
    for row in range(28):
        y = 720 - row * 15
        if x == 72 and row == 12:
            before = "comparison uses D"
            pdf.drawString(x, y, before)
            script_x = x + pdf.stringWidth(before, "Times-Roman", 10)
            pdf.setFont("Times-Roman", 6)
            pdf.drawString(script_x, y + 4, "2")
            pdf.setFont("Times-Roman", 10)
            pdf.drawString(script_x + 4, y, "NN with a fixed baseline.")
        elif x == 72 and row == 13:
            pdf.drawString(x, y, "The maximum F measure of saliency detection is 0.641.")
        else:
            column = 1 if x == 72 else 2
            pdf.drawString(x, y, f"Column {column} body line {row:02d} describes the network.")
pdf.save()
