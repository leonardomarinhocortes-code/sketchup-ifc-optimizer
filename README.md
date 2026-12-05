# Limpador IFC (SketchUp e Revit)

**Um único executável que deixa o IFC leve antes de importar no Revit.**
Arraste o `.ifc` sobre o `LimpadorIFC.exe` e pronto: ao lado do original aparece a versão limpa.

- Não precisa instalar nada: nem Python, nem bibliotecas.
- Detecta sozinho se o arquivo veio do **SketchUp** ou do **Revit**.
- O original nunca é alterado, e o resultado é conferido antes de terminar.

| Caso real | Antes | Depois |
|---|---|---|
| Subsolo de garagem (SketchUp) | 1.156 MB | 165 MB (−86%) em 5 s |
| Loja (SketchUp) | 176 MB | 41 MB (−76%) em 1 s |
| Residência com venezianas (Revit) | 314 MB | 48 MB (−85%) em 3 s |

*Read this in [English](README.en.md).*

---

## Download e uso

1. **[⬇ Baixar o LimpadorIFC.exe](https://github.com/leonardomarinhocortes-code/sketchup-ifc-optimizer/releases/latest/download/LimpadorIFC.exe)** (ou o botão verde **Code → Download ZIP**, que traz só o executável).
2. Arraste um ou mais arquivos `.ifc` sobre ele.

```
SEU_ARQUIVO.ifc          (original, intacto)
SEU_ARQUIVO_limpo.ifc    <-- veio do SketchUp
SEU_ARQUIVO_leve.ifc     <-- veio do Revit
```

No fim aparece um resumo com o tamanho antes e depois.

> Na primeira vez o Windows SmartScreen pode avisar que o programa não é conhecido.
> Clique em **Mais informações → Executar assim mesmo**.

---

## O que ele faz

### IFC do SketchUp → `_limpo.ifc`

O export do SketchUp (IFC2X3, faceted BREP) incha por dois motivos, e os dois são tratados:

1. **Entourage**: móveis, carros, vegetação e decoração saem como `IfcBuildingElementProxy`
   hiper-detalhados. Eles não servem numa base de Revit e concentram a maior parte das faces.
   São removidos, junto com a geometria e as relações que eram só deles.
2. **Vértices duplicados**: cada vértice de cada face vira um `IfcCartesianPoint` novo. Os
   pontos idênticos (até 6 casas decimais) são fundidos. A malha fica exatamente igual.

Vigas, guarda-corpos, portas, pavimentos, propriedades e os proxies arquitetônicos grandes
(rampas, paredes, terreno) são preservados.

Um objeto é tratado como entourage se for:

- **lixo disperso**: maior dimensão ≥ 150 m (geometria "explodida" do SketchUp, que aparece
  no Revit como uma nuvem de pontos);
- **repetido e pequeno**: família com ≥ 3 cópias e maior dimensão ≤ 4,5 m;
- **pequeno e muito denso**: ≥ 30.000 faces e ≤ 2,5 m;
- **pequeno**: maior dimensão ≤ 3 m.

### IFC do Revit → `_leve.ifc`

O peso costuma vir de famílias de biblioteca super-detalhadas, como as portas e janelas
**venezianas**, em que cada palheta de 50 × 2 × 0,3 cm vem com ~3.400 triângulos.

O limpador procura peças que são **placas finas retangulares e pesadas** (≤ 2 cm de espessura,
≥ 500 triângulos, forma e contorno de caixa) e troca cada uma pela sua caixa orientada exata,
com 12 triângulos. Elementos, GUIDs, Psets, materiais, aberturas e pavimentos ficam idênticos.
A unidade do arquivo (mm, cm, m, pé, polegada) é convertida antes de medir.

![Original × leve: mesma aparência, cerca de 35× menos triângulos](comparacao_venezianas.png)

### Conferência no fim

Antes de dar o arquivo como pronto, o limpador relê o resultado e confere que nenhuma
referência `#id` ficou órfã. No modo Revit, também confere que todos os GUIDs do original
continuam lá. Se algo não bater, ele mostra **[FALHA]** em vez de "concluído": nesse caso não
use o arquivo gerado.

---

## Linha de comando (opcional)

```
LimpadorIFC.exe ARQUIVO.ifc [mais arquivos...] [opções]

  --preview, --previa   só mostra o relatório, não grava nada
  --guids lista.txt     (SketchUp) remove só os GUIDs listados, um por linha
  --sketchup | --revit  força o modo, em vez de detectar pelo cabeçalho
  --sem-pausa           não espera ENTER no fim
```

Use `--preview` quando desconfiar que a regra automática vai apagar algo que você quer
manter. Os GUIDs aparecem no relatório, prontos para montar uma lista para `--guids`.

---

## Compilar a partir do código

O código está em [`rust/`](rust/) (ele fica fora do ZIP de download, mas está todo aqui no repositório) e não usa nenhuma biblioteca externa em tempo de execução.

```
cd rust
cargo build --release
```

Gera `rust/target/release/LimpadorIFC.exe`, com runtime estático e ícone embutido.

### Scripts Python originais

`limpar_ifc.py` (SketchUp, só biblioteca padrão) e `simplificar_revit_ifc.py` (Revit, requer
`ifcopenshell`, `numpy` e `scipy`) continuam na pasta como referência. O executável foi
validado contra eles: no modo SketchUp a saída é idêntica byte a byte e de 15 a 20 vezes mais
rápida. No modo Revit, as entidades, os GUIDs e a geometria são os mesmos.

---

## Avisos

- Feito para o export IFC2X3 faceted BREP do SketchUp e para o export IFC do Revit. Arquivos
  de outras ferramentas são tratados no modo Revit.
- A conferência prova que o arquivo continua íntegro. Ela não prova que a regra de remoção
  acertou a sua intenção. **Abra o resultado antes de confiar nele** e mantenha backup.

## Licença

[MIT](LICENSE) © Leonardo Marinho Côrtes
