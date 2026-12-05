//! Modo SketchUp (porta fiel do antigo `limpar_ifc.py`).
//!
//! Numa só operação, gerando `<nome>_limpo.ifc`:
//!   1. remove o entourage (móveis, vegetação, carros, decoração, lixo disperso) e
//!      toda a geometria desses objetos, corrigindo as relações
//!      (IfcRelContainedInSpatialStructure / IfcRelDefinesByProperties);
//!   2. deduplica os IfcCartesianPoint idênticos (sem perda: mesma malha);
//!   3. verifica que não sobrou nenhuma referência #id órfã.
//!
//! O entourage é removido ANTES do dedup (no arquivo original cada objeto ocupa um
//! bloco de ids contíguos e autossuficientes; depois do dedup os pontos ficam
//! compartilhados). Tudo em streaming: aguenta arquivos de mais de 1 GB.

use crate::util::{cada_ref, digitos_u32, mb, ws, FxMap};
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::Path;

// ----- parâmetros da regra automática de entourage -----
const MIN_COPIAS: usize = 3; // família repetida com pelo menos N cópias
const MAXDIM_REPETIDO: f64 = 4.5; // m (repetidos pequenos/médios = entourage)
const MIN_FACES_DENSO: u64 = 30000;
const MAXDIM_DENSO: f64 = 2.5; // m (objeto pequeno e muito detalhado = decoração)
const MAXDIM_MANTER: f64 = 3.0; // m (proxies menores que isto são removidos)
const MAXDIM_LIXO: f64 = 150.0; // m (bbox absurdo = geometria dispersa/lixo)
const TOL_DECIMAIS: usize = 6; // casas decimais para fundir vértices (mm)

/// Tipos que são geometria "interna" de um produto (deletáveis junto com o bloco).
const GEOM: [&[u8]; 18] = [
    b"IFCCARTESIANPOINT",
    b"IFCDIRECTION",
    b"IFCLOCALPLACEMENT",
    b"IFCAXIS2PLACEMENT3D",
    b"IFCPRODUCTDEFINITIONSHAPE",
    b"IFCSHAPEREPRESENTATION",
    b"IFCFACETEDBREP",
    b"IFCCLOSEDSHELL",
    b"IFCFACE",
    b"IFCFACEOUTERBOUND",
    b"IFCFACEBOUND",
    b"IFCPOLYLOOP",
    b"IFCSTYLEDITEM",
    b"IFCPRESENTATIONSTYLEASSIGNMENT",
    b"IFCSURFACESTYLE",
    b"IFCSURFACESTYLESHADING",
    b"IFCSURFACESTYLERENDERING",
    b"IFCCOLOURRGB",
];

fn e_geom(t: &[u8]) -> bool {
    GEOM.iter().any(|g| *g == t)
}

/// Cabeçalho de uma linha de entidade: `#id = TIPO(`
#[derive(Clone, Copy)]
struct Cab {
    id: u32,
    t0: usize,
    t1: usize,
    /// posição do '(' que abre os argumentos
    par: usize,
}

/// Equivalente ao regex `^#(\d+)\s*=\s*([A-Z0-9]+)\(`.
fn cabecalho(l: &[u8]) -> Option<Cab> {
    if l.first() != Some(&b'#') {
        return None;
    }
    let n = l.len();
    let mut i = 1;
    while i < n && l[i].is_ascii_digit() {
        i += 1;
    }
    if i == 1 {
        return None;
    }
    let id = digitos_u32(&l[1..i]);
    while i < n && ws(l[i]) {
        i += 1;
    }
    if i >= n || l[i] != b'=' {
        return None;
    }
    i += 1;
    while i < n && ws(l[i]) {
        i += 1;
    }
    let t0 = i;
    while i < n && (l[i].is_ascii_uppercase() || l[i].is_ascii_digit()) {
        i += 1;
    }
    if i == t0 || i >= n || l[i] != b'(' {
        return None;
    }
    Some(Cab { id, t0, t1: i, par: i })
}

/// Equivalente ao `re.findall(r'[-+]?[\d.]+(?:[eE][-+]?\d+)?', s)`.
fn numeros(s: &[u8], mut f: impl FnMut(&[u8])) {
    let n = s.len();
    let mut i = 0;
    while i < n {
        let ini = i;
        let mut j = i;
        if s[j] == b'+' || s[j] == b'-' {
            j += 1;
        }
        let k = j;
        while j < n && (s[j].is_ascii_digit() || s[j] == b'.') {
            j += 1;
        }
        if j == k {
            i += 1;
            continue;
        }
        if j < n && (s[j] == b'e' || s[j] == b'E') {
            let mut e = j + 1;
            if e < n && (s[e] == b'+' || s[e] == b'-') {
                e += 1;
            }
            let ds = e;
            while e < n && s[e].is_ascii_digit() {
                e += 1;
            }
            if e > ds {
                j = e;
            }
        }
        f(&s[ini..j]);
        i = j;
    }
}

fn num_f64(s: &[u8]) -> Option<f64> {
    std::str::from_utf8(s).ok()?.parse::<f64>().ok()
}

/// Lê o arquivo linha a linha (como o Python em modo texto: \r\n vira \n).
fn cada_linha(caminho: &Path, mut f: impl FnMut(&[u8])) -> std::io::Result<()> {
    let mut r = BufReader::with_capacity(1 << 22, File::open(caminho)?);
    let mut buf: Vec<u8> = Vec::with_capacity(1 << 16);
    loop {
        buf.clear();
        let n = r.read_until(b'\n', &mut buf)?;
        if n == 0 {
            break;
        }
        if buf.len() >= 2 && buf[buf.len() - 2] == b'\r' && buf[buf.len() - 1] == b'\n' {
            let l = buf.len();
            buf[l - 2] = b'\n';
            buf.truncate(l - 1);
        }
        f(&buf);
    }
    Ok(())
}

struct Proxy {
    id: u32,
    guid: String,
    repr: Option<u32>,
    bbox: [f64; 6],
    tem_primeiro_pt: bool,
}

struct Analise {
    proxies: Vec<Proxy>,
    /// índices (em `proxies`) dos que têm representação, na ordem do arquivo
    com_repr: Vec<usize>,
    faces: Vec<u64>,
    dims: Vec<(f64, f64, f64)>,
    copias: Vec<usize>,
    max_id: u32,
}

// ---------------------------------------------------------------- passada 1
fn analisar(caminho: &Path) -> std::io::Result<Analise> {
    let mut proxies: Vec<Proxy> = Vec::new();
    let mut proddef_reps: FxMap<u32, Vec<u32>> = FxMap::default();
    let mut shaperep_breps: FxMap<u32, Vec<u32>> = FxMap::default();
    let mut brep_shell: FxMap<u32, u32> = FxMap::default();
    let mut shell_faces: FxMap<u32, u64> = FxMap::default();
    let mut cur: Option<usize> = None;
    let mut max_id: u32 = 0;

    cada_linha(caminho, |l| {
        let Some(c) = cabecalho(l) else { return };
        let eid = c.id;
        if eid > max_id && eid != u32::MAX {
            max_id = eid;
        }
        let tipo = &l[c.t0..c.t1];
        let corpo = &l[c.par..];

        if tipo == b"IFCBUILDINGELEMENTPROXY" {
            let mut refs = Vec::with_capacity(4);
            cada_ref(corpo, |r, _, _| refs.push(r));
            let guid = l
                .iter()
                .position(|&b| b == b'\'')
                .and_then(|a| {
                    l[a + 1..]
                        .iter()
                        .position(|&b| b == b'\'')
                        .map(|z| String::from_utf8_lossy(&l[a + 1..a + 1 + z]).into_owned())
                })
                .unwrap_or_default();
            proxies.push(Proxy {
                id: eid,
                guid,
                repr: if refs.len() >= 3 { Some(refs[2]) } else { None },
                bbox: [1e30, 1e30, 1e30, -1e30, -1e30, -1e30],
                tem_primeiro_pt: false,
            });
            cur = Some(proxies.len() - 1);
        } else if !e_geom(tipo) {
            cur = None;
        }

        match tipo {
            b"IFCPRODUCTDEFINITIONSHAPE" => {
                let mut v = Vec::new();
                cada_ref(corpo, |r, _, _| v.push(r));
                proddef_reps.insert(eid, v);
            }
            b"IFCSHAPEREPRESENTATION" => {
                let mut v = Vec::new();
                cada_ref(corpo, |r, _, _| v.push(r));
                if !v.is_empty() {
                    v.remove(0);
                }
                shaperep_breps.insert(eid, v);
            }
            b"IFCFACETEDBREP" => {
                let mut primeiro = None;
                cada_ref(corpo, |r, _, _| {
                    if primeiro.is_none() {
                        primeiro = Some(r)
                    }
                });
                if let Some(r) = primeiro {
                    brep_shell.insert(eid, r);
                }
            }
            b"IFCCLOSEDSHELL" => {
                let mut n = 0u64;
                cada_ref(corpo, |_, _, _| n += 1);
                shell_faces.insert(eid, n);
            }
            b"IFCCARTESIANPOINT" => {
                if let Some(pi) = cur {
                    let p = &mut proxies[pi];
                    if !p.tem_primeiro_pt {
                        // 1º ponto do bloco = ponto de placement (origem) -> ignora
                        p.tem_primeiro_pt = true;
                        return;
                    }
                    let mut v: [f64; 3] = [0.0; 3];
                    let mut k = 0;
                    let mut ok = true;
                    numeros(corpo, |s| {
                        if k < 3 {
                            match num_f64(s) {
                                Some(x) => v[k] = x,
                                None => ok = false,
                            }
                        }
                        k += 1;
                    });
                    if k >= 3 && ok {
                        let b = &mut p.bbox;
                        let (x, y, z) = (v[0], v[1], v[2]);
                        if x < b[0] {
                            b[0] = x
                        }
                        if y < b[1] {
                            b[1] = y
                        }
                        if z < b[2] {
                            b[2] = z
                        }
                        if x > b[3] {
                            b[3] = x
                        }
                        if y > b[4] {
                            b[4] = y
                        }
                        if z > b[5] {
                            b[5] = z
                        }
                    }
                }
            }
            _ => {}
        }
    })?;

    // faces por proxy (só os que têm representação, na ordem do arquivo)
    let mut com_repr = Vec::new();
    let mut faces = vec![0u64; proxies.len()];
    for (i, p) in proxies.iter().enumerate() {
        let Some(rid) = p.repr else { continue };
        com_repr.push(i);
        let mut f = 0u64;
        if let Some(reps) = proddef_reps.get(&rid) {
            for srep in reps {
                if let Some(breps) = shaperep_breps.get(srep) {
                    for brep in breps {
                        if let Some(sh) = brep_shell.get(brep) {
                            f += shell_faces.get(sh).copied().unwrap_or(0);
                        }
                    }
                }
            }
        }
        faces[i] = f;
    }

    // dimensões (m) — o SketchUp exporta em mm
    let dims: Vec<(f64, f64, f64)> = proxies
        .iter()
        .map(|p| {
            let b = p.bbox;
            if b[3] < b[0] {
                (0.0, 0.0, 0.0)
            } else {
                (
                    (b[3] - b[0]) / 1000.0,
                    (b[4] - b[1]) / 1000.0,
                    (b[5] - b[2]) / 1000.0,
                )
            }
        })
        .collect();

    // grupos por nº de faces (componentes repetidos)
    let mut grupos: FxMap<u64, usize> = FxMap::default();
    for &i in &com_repr {
        *grupos.entry(faces[i]).or_insert(0) += 1;
    }
    let mut copias = vec![0usize; proxies.len()];
    for &i in &com_repr {
        copias[i] = grupos[&faces[i]];
    }

    Ok(Analise {
        proxies,
        com_repr,
        faces,
        dims,
        copias,
        max_id,
    })
}

struct Detalhe {
    idx: usize,
    motivo: String,
}

fn escolher_auto(a: &Analise) -> Vec<Detalhe> {
    let mut det = Vec::new();
    for &i in &a.com_repr {
        let f = a.faces[i];
        let (dx, dy, dz) = a.dims[i];
        let maxd = dx.max(dy).max(dz);
        let n = a.copias[i];
        let motivo = if maxd >= MAXDIM_LIXO {
            Some(format!("bbox absurdo ({:.0}m) - geometria dispersa/lixo", maxd))
        } else if n >= MIN_COPIAS && maxd <= MAXDIM_REPETIDO {
            Some(format!("repetido x{}, pequeno ({:.1}m)", n, maxd))
        } else if f >= MIN_FACES_DENSO && maxd <= MAXDIM_DENSO {
            Some(format!("denso ({} faces) e pequeno ({:.1}m)", f, maxd))
        } else if maxd <= MAXDIM_MANTER {
            Some(format!("pequeno ({:.1}m) - móvel/objeto", maxd))
        } else {
            None
        };
        if let Some(m) = motivo {
            det.push(Detalhe { idx: i, motivo: m });
        }
    }
    det.sort_by(|x, y| a.faces[y.idx].cmp(&a.faces[x.idx]));
    det
}

/// Percorre o IFC entregando só as linhas que sobrevivem à remoção do entourage.
/// Um proxy removido leva junto todo o bloco de geometria que o segue.
fn mantidas(
    caminho: &Path,
    remover: &[bool],
    mut f: impl FnMut(&[u8], Option<Cab>),
) -> std::io::Result<()> {
    let mut deletando = false;
    cada_linha(caminho, |l| {
        let Some(c) = cabecalho(l) else {
            f(l, None);
            return;
        };
        let tipo = &l[c.t0..c.t1];
        if tipo == b"IFCBUILDINGELEMENTPROXY" {
            deletando = remover.get(c.id as usize).copied().unwrap_or(false);
            if deletando {
                return;
            }
        } else if !e_geom(tipo) {
            deletando = false;
        } else if deletando {
            return;
        }
        f(l, Some(c));
    })
}

/// Equivalente ao `IFCCARTESIANPOINT\(\((.*?)\)\)\s*;` — devolve o miolo.
fn miolo_ponto(l: &[u8], c: &Cab) -> Option<(usize, usize)> {
    let ini = c.par + 1;
    if ini >= l.len() || l[ini] != b'(' {
        return None;
    }
    let a = ini + 1;
    let mut k = a;
    while k + 1 < l.len() {
        if l[k] == b'\n' {
            return None;
        }
        if l[k] == b')' && l[k + 1] == b')' {
            let mut j = k + 2;
            while j < l.len() && ws(l[j]) {
                j += 1;
            }
            if j < l.len() && l[j] == b';' {
                return Some((a, k));
            }
        }
        k += 1;
    }
    None
}

fn chave_coord(s: &[u8], buf: &mut Vec<u8>) -> bool {
    let mut v = [0.0f64; 3];
    let mut k = 0;
    let mut ok = true;
    numeros(s, |t| {
        if k < 3 {
            match num_f64(t) {
                Some(x) => v[k] = x,
                None => ok = false,
            }
        }
        k += 1;
    });
    if k < 3 || !ok {
        return false;
    }
    buf.clear();
    let _ = write!(
        buf,
        "{:.p$},{:.p$},{:.p$}",
        v[0],
        v[1],
        v[2],
        p = TOL_DECIMAIS
    );
    true
}

// ---------------------------------------------------------------- passada 2
fn mapear_pontos(
    caminho: &Path,
    remover: &[bool],
    max_id: u32,
) -> std::io::Result<(Vec<u32>, usize, usize, usize)> {
    let mut canon: FxMap<Box<[u8]>, u32> = FxMap::default();
    let mut remap = vec![0u32; max_id as usize + 1];
    let mut total = 0usize;
    let mut dups = 0usize;
    let mut buf = Vec::with_capacity(64);
    mantidas(caminho, remover, |l, c| {
        let Some(c) = c else { return };
        if &l[c.t0..c.t1] != b"IFCCARTESIANPOINT" {
            return;
        }
        let Some((a, z)) = miolo_ponto(l, &c) else { return };
        total += 1;
        if !chave_coord(&l[a..z], &mut buf) {
            return;
        }
        match canon.get(buf.as_slice()) {
            None => {
                canon.insert(buf.clone().into_boxed_slice(), c.id);
            }
            Some(&k) => {
                if (c.id as usize) < remap.len() && remap[c.id as usize] == 0 {
                    dups += 1;
                }
                if (c.id as usize) < remap.len() {
                    remap[c.id as usize] = k;
                }
            }
        }
    })?;
    Ok((remap, total, canon.len(), dups))
}

/// Remove ids deletados da 1ª lista `(#..,#..)` da linha (relação).
/// Devolve None se a lista ficou vazia (a relação deve ser descartada).
fn filtra_lista(l: &[u8], remover: &[bool]) -> Option<(Vec<u8>, usize)> {
    let n = l.len();
    for p in 0..n {
        if l[p] != b'(' {
            continue;
        }
        // tenta casar \(\s*#\d+(?:\s*,\s*#\d+)*\s*\)
        let mut i = p + 1;
        let mut ids: Vec<u32> = Vec::new();
        let mut ok = false;
        loop {
            while i < n && ws(l[i]) {
                i += 1;
            }
            if i >= n || l[i] != b'#' {
                break;
            }
            let d0 = i + 1;
            let mut j = d0;
            while j < n && l[j].is_ascii_digit() {
                j += 1;
            }
            if j == d0 {
                break;
            }
            ids.push(digitos_u32(&l[d0..j]));
            i = j;
            while i < n && ws(l[i]) {
                i += 1;
            }
            if i < n && l[i] == b',' {
                i += 1;
                continue;
            }
            if i < n && l[i] == b')' {
                ok = true;
            }
            break;
        }
        if !ok {
            continue;
        }
        let fim = i + 1;
        let keep: Vec<u32> = ids
            .iter()
            .copied()
            .filter(|&x| !remover.get(x as usize).copied().unwrap_or(false))
            .collect();
        if keep.len() == ids.len() {
            return Some((l.to_vec(), 0));
        }
        if keep.is_empty() {
            return None;
        }
        let mut out = Vec::with_capacity(n);
        out.extend_from_slice(&l[..p]);
        out.push(b'(');
        for (k, id) in keep.iter().enumerate() {
            if k > 0 {
                out.extend_from_slice(b", ");
            }
            let _ = write!(out, "#{}", id);
        }
        out.push(b')');
        out.extend_from_slice(&l[fim..]);
        return Some((out, ids.len() - keep.len()));
    }
    Some((l.to_vec(), 0))
}

struct ResultadoEscrita {
    orfas: Vec<u32>,
    definidos: usize,
    pts_desc: usize,
    rels_ed: usize,
    rels_dp: usize,
}

// ---------------------------------------------------------------- passada 3
fn escrever(
    caminho: &Path,
    saida: &Path,
    remover: &[bool],
    remap: &[u32],
    max_id: u32,
) -> std::io::Result<ResultadoEscrita> {
    let mut w = BufWriter::with_capacity(1 << 22, File::create(saida)?);
    let tam = max_id as usize + 1;
    let mut definidos = vec![false; tam];
    let mut referenciados = vec![false; tam];
    let mut ref_fora: Vec<u32> = Vec::new();
    let mut n_def = 0usize;
    let (mut pts_desc, mut rels_ed, mut rels_dp) = (0usize, 0usize, 0usize);
    let mut erro: Option<std::io::Error> = None;
    let mut rhs: Vec<u8> = Vec::with_capacity(1 << 12);

    mantidas(caminho, remover, |l, c| {
        if erro.is_some() {
            return;
        }
        let Some(c) = c else {
            if let Err(e) = w.write_all(l) {
                erro = Some(e);
            }
            return;
        };
        let tipo = &l[c.t0..c.t1];
        let editada;
        let mut linha: &[u8] = l;
        if tipo == b"IFCRELCONTAINEDINSPATIALSTRUCTURE" || tipo == b"IFCRELDEFINESBYPROPERTIES" {
            match filtra_lista(l, remover) {
                None => {
                    rels_dp += 1;
                    return;
                }
                Some((nova, removidos)) => {
                    if removidos > 0 {
                        rels_ed += 1;
                    }
                    editada = nova;
                    linha = &editada;
                }
            }
        }
        let eq = linha.iter().position(|&b| b == b'=').unwrap();
        let eid = c.id;
        if (eid as usize) < remap.len() && remap[eid as usize] != 0 {
            pts_desc += 1; // definição de ponto duplicado -> descartar
            return;
        }
        // substitui as referências aos pontos duplicados
        rhs.clear();
        let lado = &linha[eq + 1..];
        let mut ult = 0;
        cada_ref(lado, |r, a, z| {
            let canon = remap.get(r as usize).copied().unwrap_or(0);
            if canon != 0 {
                rhs.extend_from_slice(&lado[ult..a]);
                let _ = write!(rhs, "#{}", canon);
                ult = z;
            }
        });
        rhs.extend_from_slice(&lado[ult..]);
        if let Err(e) = w.write_all(&linha[..eq + 1]).and_then(|_| w.write_all(&rhs)) {
            erro = Some(e);
            return;
        }
        if (eid as usize) < tam && !definidos[eid as usize] {
            definidos[eid as usize] = true;
            n_def += 1;
        }
        cada_ref(&rhs, |r, _, _| {
            if (r as usize) < tam {
                referenciados[r as usize] = true;
            } else {
                ref_fora.push(r);
            }
        });
    })?;
    if let Some(e) = erro {
        return Err(e);
    }
    w.flush()?;

    let mut orfas: Vec<u32> = (0..tam)
        .filter(|&i| referenciados[i] && !definidos[i])
        .map(|i| i as u32)
        .collect();
    ref_fora.sort_unstable();
    ref_fora.dedup();
    orfas.extend(ref_fora);
    Ok(ResultadoEscrita {
        orfas,
        definidos: n_def,
        pts_desc,
        rels_ed,
        rels_dp,
    })
}

pub struct Opcoes<'a> {
    pub preview: bool,
    pub guids: Option<&'a Path>,
}

/// Executa a limpeza. Devolve Ok(true) se gerou o arquivo e passou na conferência.
pub fn executar(original: &Path, op: &Opcoes) -> Result<bool, String> {
    let linha = "=".repeat(94);
    let traco = "-".repeat(94);
    let nome = original
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let stem = original
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = original
        .extension()
        .map(|s| format!(".{}", s.to_string_lossy()))
        .unwrap_or_default();
    if stem.to_lowercase().ends_with("_limpo") {
        println!(
            "[AVISO] '{}' já parece ser um arquivo limpo; a saída virará '{}_limpo{}'.",
            nome, stem, ext
        );
    }
    let saida = original.with_file_name(format!("{}_limpo{}", stem, ext));
    let tam_in = mb(original);

    println!("{}", linha);
    println!("LIMPADOR IFC — modo SketchUp (remove entourage + funde vértices)");
    println!("Arquivo: {} ({:.1} MB)", original.display(), tam_in);
    println!("{}", linha);

    println!("\n[1/3] Analisando objetos...");
    let a = analisar(original).map_err(|e| format!("Falha ao ler o arquivo: {}", e))?;
    let total_faces: u64 = a.com_repr.iter().map(|&i| a.faces[i]).sum::<u64>().max(1);
    println!(
        "      proxies: {} | faces totais: {}",
        a.com_repr.len(),
        total_faces
    );

    let detalhe: Vec<Detalhe> = if let Some(g) = op.guids {
        let txt = std::fs::read_to_string(g)
            .map_err(|e| format!("Não consegui ler a lista de GUIDs '{}': {}", g.display(), e))?;
        let alvo: std::collections::HashSet<&str> =
            txt.lines().map(|l| l.trim()).filter(|l| !l.is_empty()).collect();
        let mut d: Vec<Detalhe> = a
            .com_repr
            .iter()
            .copied()
            .filter(|&i| alvo.contains(a.proxies[i].guid.as_str()))
            .map(|i| Detalhe {
                idx: i,
                motivo: "manual".into(),
            })
            .collect();
        d.sort_by(|x, y| a.faces[y.idx].cmp(&a.faces[x.idx]));
        d
    } else {
        escolher_auto(&a)
    };

    let mut remover = vec![false; a.max_id as usize + 1];
    let mut rem_set = vec![false; a.proxies.len()];
    for d in &detalhe {
        remover[a.proxies[d.idx].id as usize] = true;
        rem_set[d.idx] = true;
    }
    let faces_rem: u64 = detalhe.iter().map(|d| a.faces[d.idx]).sum();
    println!();
    println!("{}", linha);
    println!(
        "SERÃO REMOVIDOS: {} objetos | {} faces ({:.1}% da malha)",
        detalhe.len(),
        faces_rem,
        100.0 * faces_rem as f64 / total_faces as f64
    );
    println!("{}", linha);
    println!(
        "{:<22} {:>10} {:>6}  {:<20}  {}",
        "GUID", "FACES", "cópias", "TAM (m)", "motivo"
    );
    println!("{}", traco);
    for d in detalhe.iter().take(40) {
        let (dx, dy, dz) = a.dims[d.idx];
        println!(
            "{:<22} {:>10} {:>6}  {:<20}  {}",
            a.proxies[d.idx].guid,
            a.faces[d.idx],
            a.copias[d.idx],
            format!("{:.1}x{:.1}x{:.1}", dx, dy, dz),
            d.motivo
        );
    }
    if detalhe.len() > 40 {
        println!("   ... e mais {} objetos", detalhe.len() - 40);
    }

    let mut mantidos: Vec<usize> = a.com_repr.iter().copied().filter(|&i| !rem_set[i]).collect();
    mantidos.sort_by(|&x, &y| {
        let kx = (a.faces[x], &a.proxies[x].guid, a.dims[x]);
        let ky = (a.faces[y], &a.proxies[y].guid, a.dims[y]);
        ky.partial_cmp(&kx).unwrap_or(std::cmp::Ordering::Equal)
    });
    println!("{}", traco);
    println!("MAIORES OBJETOS MANTIDOS (confira se algum é entourage que você queira tirar):");
    for &i in mantidos.iter().take(8) {
        let (dx, dy, dz) = a.dims[i];
        println!(
            "   {:<22} {:>10} faces  {:.1}x{:.1}x{:.1} m  ({:.1}%)",
            a.proxies[i].guid,
            a.faces[i],
            dx,
            dy,
            dz,
            100.0 * a.faces[i] as f64 / total_faces as f64
        );
    }
    println!("{}", traco);

    if op.preview {
        println!("\n[PRÉVIA] nenhum arquivo escrito. Rode sem --preview para gerar.");
        return Ok(true);
    }

    println!("\n[2/3] Mapeando vértices duplicados...");
    let (remap, total_pts, unicos, dups) = mapear_pontos(original, &remover, a.max_id)
        .map_err(|e| format!("Falha ao ler o arquivo: {}", e))?;
    println!(
        "      pontos: {} | únicos: {} | duplicados: {} ({:.1}%)",
        total_pts,
        unicos,
        dups,
        if total_pts > 0 {
            100.0 * dups as f64 / total_pts as f64
        } else {
            0.0
        }
    );

    println!(
        "\n[3/3] Escrevendo {} ...",
        saida.file_name().unwrap().to_string_lossy()
    );
    let r = escrever(original, &saida, &remover, &remap, a.max_id)
        .map_err(|e| format!("Falha ao gravar '{}': {}", saida.display(), e))?;
    println!(
        "      pontos removidos: {} | relações editadas: {} | descartadas: {}",
        r.pts_desc, r.rels_ed, r.rels_dp
    );
    if !r.orfas.is_empty() {
        let ex: Vec<String> = r.orfas.iter().take(10).map(|o| format!("#{}", o)).collect();
        println!(
            "\n[FALHA] {} referências órfãs! Exemplos: {}",
            r.orfas.len(),
            ex.join(", ")
        );
        return Ok(false);
    }
    println!(
        "      integridade OK: {} ids definidos, nenhuma referência órfã.",
        r.definidos
    );

    let tam_out = mb(&saida);
    println!("\n{}", linha);
    println!("CONCLUÍDO");
    println!("Original : {} ({:.1} MB)", nome, tam_in);
    println!(
        "Final    : {} ({:.1} MB)",
        saida.file_name().unwrap().to_string_lossy(),
        tam_out
    );
    if tam_in > 0.0 {
        println!("Redução  : {:.1}%", 100.0 * (tam_in - tam_out) / tam_in);
    }
    println!("{}", linha);
    println!("Importe no Revit: {}", saida.display());
    Ok(true)
}
