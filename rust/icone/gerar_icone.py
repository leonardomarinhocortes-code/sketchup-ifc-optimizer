# Gera icone.ico (16..256 px) do LimpadorIFC.exe. Rode: python gerar_icone.py
from PIL import Image, ImageDraw
import math, os
S = 1024  # desenha grande e reduz (antialias)
im = Image.new("RGBA", (S, S), (0, 0, 0, 0))
d = ImageDraw.Draw(im)

# fundo: quadrado arredondado azul ardosia (accent MC Engenharia)
d.rounded_rectangle([40, 40, S - 40, S - 40], radius=200, fill=(61, 90, 128, 255))

# cubo isometrico (modelo IFC)
cx, cy, r = S * 0.46, S * 0.56, S * 0.30
def p(a, k=1.0):
    return (cx + r * k * math.cos(math.radians(a)), cy + r * k * math.sin(math.radians(a)))
topo  = [p(-90), p(-30), (cx, cy), p(-150)]
esq   = [p(-150), (cx, cy), p(90), p(150)]
dir_  = [(cx, cy), p(-30), p(30), p(90)]
d.polygon(topo, fill=(233, 238, 244, 255))
d.polygon(esq,  fill=(168, 190, 214, 255))
d.polygon(dir_, fill=(120, 150, 185, 255))
w = 14
for f in (topo, esq, dir_):
    d.line(f + [f[0]], fill=(43, 65, 96, 255), width=w, joint="curve")

# brilhos de "limpo" (estrelas de 4 pontas)
def estrela(x, y, R, cor):
    pts = []
    for i in range(8):
        a = math.radians(i * 45 - 90)
        rr = R if i % 2 == 0 else R * 0.28
        pts.append((x + rr * math.cos(a), y + rr * math.sin(a)))
    d.polygon(pts, fill=cor)
amarelo = (255, 209, 64, 255)
estrela(S * 0.77, S * 0.24, S * 0.15, amarelo)
estrela(S * 0.86, S * 0.47, S * 0.07, amarelo)
estrela(S * 0.62, S * 0.13, S * 0.055, amarelo)

aqui = os.path.dirname(os.path.abspath(__file__))
im.resize((256, 256), Image.LANCZOS).save(os.path.join(aqui, "icone.png"))
im.resize((256, 256), Image.LANCZOS).save(
    os.path.join(aqui, "icone.ico"),
    sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)])
print("ok")
