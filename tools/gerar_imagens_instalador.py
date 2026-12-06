"""Gera as imagens do instalador do Rajada (Windows/NSIS).

- lateral.bmp (164x314): faixa das telas de boas-vindas e final — rajadas de vento amarelas
  sobre preto, com o ícone e o nome embaixo.
- topo.bmp (150x57): canto do cabeçalho das demais telas.

Desenha em 4x e reduz, para as curvas ficarem suaves. Uso:
    python tools/gerar_imagens_instalador.py
"""

import math
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

RAIZ = Path(__file__).resolve().parent.parent
SAIDA = RAIZ / "app" / "src-tauri" / "installer"
ICONE = RAIZ / "app" / "src-tauri" / "icons" / "icon.png"
FONTE = Path("C:/Windows/Fonts/segoeuib.ttf")

AMARELO = (255, 214, 10)
PRETO = (14, 14, 14)
BRANCO = (255, 255, 255)
GIZ = (201, 199, 190)
ESCALA = 4


def rajada(draw, x, y, comprimento, raio, largura, cor, onda=0.0):
    """Uma rajada: linha que ondula de leve e termina enrolando num caracol."""
    pontos = []
    passos = 60
    for i in range(passos + 1):
        t = i / passos
        px = x + t * comprimento
        py = y + math.sin(t * math.pi * 1.5) * onda
        pontos.append((px, py))
    fim_x, fim_y = pontos[-1]
    # Caracol: sobe girando para trás, encolhendo o raio.
    centro_x, centro_y = fim_x, fim_y - raio
    for i in range(1, 70):
        angulo = math.pi / 2 - i * (math.pi * 1.6 / 70)
        r = raio * (1 - i / 140)
        pontos.append((centro_x + r * math.cos(angulo), centro_y + r * math.sin(angulo)))
    draw.line(pontos, fill=cor, width=largura, joint="curve")
    for ponta in (pontos[0], pontos[-1]):
        meia = largura / 2
        draw.ellipse((ponta[0] - meia, ponta[1] - meia, ponta[0] + meia, ponta[1] + meia), fill=cor)


def lateral():
    largura, altura = 164 * ESCALA, 314 * ESCALA
    img = Image.new("RGB", (largura, altura), PRETO)
    draw = ImageDraw.Draw(img)
    s = ESCALA
    rajada(draw, 14 * s, 64 * s, 92 * s, 16 * s, 5 * s, AMARELO, onda=5 * s)
    rajada(draw, 30 * s, 104 * s, 84 * s, 12 * s, 4 * s, AMARELO, onda=4 * s)
    rajada(draw, 10 * s, 138 * s, 66 * s, 9 * s, 3 * s, GIZ, onda=3 * s)

    icone = Image.open(ICONE).convert("RGBA").resize((64 * s, 64 * s), Image.LANCZOS)
    img.paste(icone, (50 * s, 196 * s), icone)
    fonte = ImageFont.truetype(str(FONTE), 22 * s)
    texto = "Rajada"
    caixa = draw.textbbox((0, 0), texto, font=fonte)
    draw.text(((largura - (caixa[2] - caixa[0])) / 2, 268 * s), texto, font=fonte, fill=BRANCO)
    return img.resize((164, 314), Image.LANCZOS)


def topo():
    largura, altura = 150 * ESCALA, 57 * ESCALA
    img = Image.new("RGB", (largura, altura), BRANCO)
    draw = ImageDraw.Draw(img)
    s = ESCALA
    rajada(draw, 14 * s, 26 * s, 62 * s, 8 * s, 3 * s, AMARELO, onda=3 * s)
    rajada(draw, 30 * s, 42 * s, 50 * s, 6 * s, 3 * s, PRETO, onda=2 * s)
    icone = Image.open(ICONE).convert("RGBA").resize((40 * s, 40 * s), Image.LANCZOS)
    img.paste(icone, (100 * s, 9 * s), icone)
    return img.resize((150, 57), Image.LANCZOS)


def main():
    SAIDA.mkdir(parents=True, exist_ok=True)
    lateral().save(SAIDA / "lateral.bmp")
    topo().save(SAIDA / "topo.bmp")
    print(f"imagens em {SAIDA}")


if __name__ == "__main__":
    main()
