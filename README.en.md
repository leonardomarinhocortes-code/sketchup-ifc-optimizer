# IFC Cleaner (SketchUp and Revit)

**A single executable that slims down IFC files before you import them into Revit.**
Drag the `.ifc` onto `LimpadorIFC.exe` and you're done: the clean version appears next to the original.

- Nothing to install: no Python, no libraries.
- It detects on its own whether the file came from **SketchUp** or **Revit**.
- The original is never modified, and the result is checked before it finishes.

| Real-world case | Before | After |
|---|---|---|
| Underground parking (SketchUp) | 1,156 MB | 165 MB (−86%) in 5 s |
| Store (SketchUp) | 176 MB | 41 MB (−76%) in 1 s |
| House with louvered shutters (Revit) | 314 MB | 48 MB (−85%) in 3 s |

*Leia em [português](README.md).*

> The program's messages are in Brazilian Portuguese, the author's language.
> The tool itself works on any IFC.

---

## Download and usage

1. **[⬇ Download LimpadorIFC.exe](https://github.com/leonardomarinhocortes-code/sketchup-ifc-optimizer/releases/latest/download/LimpadorIFC.exe)** (or the green **Code → Download ZIP** button, which contains only the executable).
2. Drag one or more `.ifc` files onto it.

```
YOUR_FILE.ifc          (original, untouched)
YOUR_FILE_limpo.ifc    <-- came from SketchUp
YOUR_FILE_leve.ifc     <-- came from Revit
```

A before/after size summary is shown at the end.

> The first time, Windows SmartScreen may say the program is unrecognized.
> Click **More info → Run anyway**.

---

## What it does

### SketchUp IFC → `_limpo.ifc`

A SketchUp export (IFC2X3, faceted BREP) bloats for two reasons, and both are handled:

1. **Entourage**: furniture, cars, vegetation and decoration are exported as hyper-detailed
   `IfcBuildingElementProxy` objects. They are useless in a Revit base model and hold most of
   the faces. They are removed, together with the geometry and relations that belonged only
   to them.
2. **Duplicated vertices**: every vertex of every face becomes a new `IfcCartesianPoint`.
   Identical points (to 6 decimals) are merged. The mesh stays exactly the same.

Beams, railings, doors, storeys, properties and large architectural proxies (ramps, walls,
terrain) are kept.

An object is treated as entourage if it is:

- **scattered junk**: largest dimension ≥ 150 m ("exploded" SketchUp geometry that shows up
  in Revit as a point cloud);
- **repeated and small**: a family with ≥ 3 copies and largest dimension ≤ 4.5 m;
- **small and very dense**: ≥ 30,000 faces and ≤ 2.5 m;
- **small**: largest dimension ≤ 3 m.

### Revit IFC → `_leve.ifc`

The weight usually comes from over-detailed library families, such as **louvered** doors and
windows, where each 50 × 2 × 0.3 cm slat carries ~3,400 triangles.

The cleaner looks for parts that are **thin, rectangular, heavy plates** (≤ 2 cm thick,
≥ 500 triangles, box-like shape and outline) and replaces each one with its exact oriented
box, 12 triangles. Elements, GUIDs, Psets, materials, openings and storeys stay identical.
The file's length unit (mm, cm, m, ft, in) is converted before measuring.

![Original × light: same look, about 35× fewer triangles](comparacao_venezianas.png)

### Final check

Before calling the file done, the cleaner re-reads the result and checks that no `#id`
reference is left dangling. In Revit mode it also checks that every GUID of the original is
still there. If anything is off it prints **[FALHA]** (failure) instead of "concluído": do not
use the generated file in that case.

---

## Command line (optional)

```
LimpadorIFC.exe FILE.ifc [more files...] [options]

  --preview, --previa   report only, writes nothing
  --guids list.txt      (SketchUp) remove only the listed GUIDs, one per line
  --sketchup | --revit  force the mode instead of detecting it from the header
  --sem-pausa           don't wait for ENTER at the end
```

Use `--preview` when you suspect the automatic rule will delete something you want to keep.
The GUIDs are listed in the report, ready to build a list for `--guids`.

---

## Building from source

The code lives in [`rust/`](rust/) (left out of the download ZIP, but all of it is here in the repository) and uses no external libraries at runtime.

```
cd rust
cargo build --release
```

This produces `rust/target/release/LimpadorIFC.exe`, with a static runtime and an embedded icon.

### Original Python scripts

`limpar_ifc.py` (SketchUp, standard library only) and `simplificar_revit_ifc.py` (Revit,
needs `ifcopenshell`, `numpy` and `scipy`) are still in the repository for reference. The
executable was validated against them: in SketchUp mode the output is byte-for-byte identical
and 15 to 20 times faster. In Revit mode the entities, GUIDs and geometry are the same.

---

## Caveats

- Built for SketchUp's IFC2X3 faceted-BREP export and for Revit's IFC export. Files from other
  tools are handled in Revit mode.
- The check proves the file is still consistent. It does not prove the removal rule matched
  your intent. **Open the result before trusting it** and keep a backup.

## License

[MIT](LICENSE) © Leonardo Marinho Côrtes
