"""Gera o ícone original do Rajada (seta para baixo com riscos de velocidade).

Uso: python -I tools/gerar_icone.py <pasta_dos_icones> [pasta_da_interface]
Saída: icon.png (512), 32x32.png, 128x128.png, 128x128@2x.png, icon.ico (16-256)
e, se pedida, marca.png (56) para o topo da janela. Cores: amarelo e preto.
"""

import sys
from pathlib import Path

from PIL import Image, ImageDraw

BASE = 1024
YELLOW = (255, 214, 10, 255)  # amarelo do projeto (#FFD60A)
INK = (14, 14, 14, 255)  # preto do projeto (#0E0E0E)
ICO_SIZES = [(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)]


def yellow_square() -> Image.Image:
    img = Image.new("RGBA", (BASE, BASE), YELLOW)
    mask = Image.new("L", (BASE, BASE), 0)
    ImageDraw.Draw(mask).rounded_rectangle([0, 0, BASE - 1, BASE - 1], radius=230, fill=255)
    img.putalpha(mask)
    return img


def draw_symbol(img: Image.Image) -> None:
    draw = ImageDraw.Draw(img)
    # Haste e ponta da seta.
    draw.rounded_rectangle([452, 210, 572, 600], radius=60, fill=INK)
    draw.polygon([(300, 540), (724, 540), (512, 800)], fill=INK)
    # Base (a "bandeja" onde o download cai).
    draw.rounded_rectangle([280, 830, 744, 890], radius=30, fill=INK)
    # Riscos de velocidade à esquerda.
    for i, (y, length) in enumerate([(250, 150), (350, 210), (450, 120)]):
        x_end = 400 - i * 6
        draw.rounded_rectangle([x_end - length, y, x_end, y + 44], radius=22, fill=INK)


def main() -> None:
    if len(sys.argv) not in (2, 3):
        sys.exit("uso: python -I tools/gerar_icone.py <pasta_dos_icones> [pasta_da_interface]")
    out = Path(sys.argv[1])
    out.mkdir(parents=True, exist_ok=True)
    icon = yellow_square()
    draw_symbol(icon)
    icon.resize((512, 512), Image.LANCZOS).save(out / "icon.png")
    for size, name in [(32, "32x32.png"), (128, "128x128.png"), (256, "128x128@2x.png")]:
        icon.resize((size, size), Image.LANCZOS).save(out / name)
    icon.resize((256, 256), Image.LANCZOS).save(out / "icon.ico", sizes=ICO_SIZES)
    # Marca no topo da janela (56 px = 28 px em tela de alta densidade).
    if len(sys.argv) == 3:
        icon.resize((56, 56), Image.LANCZOS).save(Path(sys.argv[2]) / "marca.png")
    print(f"ícones gravados em {out}")


if __name__ == "__main__":
    main()
