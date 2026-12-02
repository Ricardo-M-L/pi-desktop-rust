"""An identifiable chart shared by both installed clients' attachment checks."""
import io
from pathlib import Path
from PIL import Image, ImageDraw

NAME = "Release-chart.png"
COLOR = (43, 192, 173)


def create(path):
    path.parent.mkdir(parents=True, exist_ok=True)
    image = Image.new("RGB", (900, 560), (25, 44, 70))
    draw = ImageDraw.Draw(image)
    for x, top in enumerate((290, 215, 150, 100)):
        draw.rounded_rectangle((130 + x*170, top, 247 + x*170, 440), radius=12, fill=COLOR)
    draw.line((92, 445, 819, 445), fill=(212, 228, 240), width=5)
    image.save(path, format="PNG")
    return path


def history(profile):
    path = create(profile/"clipboard-images"/("pi-clipboard-12345678-"+NAME))
    return "CLI alias", '"'+str(path)+'"', "Review the release chart."


def chart_bounds(screen):
    image = Image.open(io.BytesIO(screen)).convert("RGB")
    # Match only the distinctive chart bars, at thumbnail and full resolution.
    red, green, blue = image.split()
    from PIL import ImageChops
    masks = [channel.point(lambda x, c=c: 255 if abs(x-c) < 15 else 0)
             for channel, c in zip((red, green, blue), COLOR)]
    return ImageChops.multiply(ImageChops.multiply(masks[0], masks[1]), masks[2]).getbbox()
