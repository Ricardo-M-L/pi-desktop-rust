"""Locate the real text and attachment controls in screenshots of the light Linux test fixture."""


def composer_controls(image):
    pixels = image.convert("RGB").load()
    width, height = image.size
    x = int(width * 0.42)
    edges = []
    for y in range(height // 4, height - 16):
        color = pixels[x, y]
        if not (188 <= min(color) <= max(color) <= 246):
            continue
        if any(pixels[x + dx, y] != color for dx in (-48, -16, 16, 48)):
            continue
        if pixels[x, y - 1] == color or pixels[x, y + 1] == color:
            continue
        left = right = x
        while left > 0 and pixels[left - 1, y] == color:
            left -= 1
        while right + 1 < width and pixels[right + 1, y] == color:
            right += 1
        if right - left < 200:
            continue
        for top, x0, x1 in edges:
            # Only the rounded composer has matching top/bottom strokes separated by its text and toolbar.
            if 65 <= y - top <= 175 and abs(x0 - left) <= 2 and abs(x1 - right) <= 2:
                return ((x0 + x1) // 2, y - 69), (x0 + 12, y - 24)
        edges.append((y, left, right))
    raise ValueError(f"No composer outline in the {width}×{height} production window")
