//! Modo Revit (porta do antigo `simplificar_revit_ifc.py`, sem Python/numpy/scipy).
//!
//! Alivia IFCs exportados do Revit cujo peso vem de famílias super-detalhadas
//! (ex.: venezianas em que cada palheta vem com milhares de triângulos):
//!   1. dentro de cada malha (IfcFacetedBrep / IfcFaceBasedSurfaceModel /
//!      IfcShellBasedSurfaceModel) acha as peças soltas que são "placas finas";
//!   2. troca cada uma pela sua caixa orientada (8 vértices, 6 faces);
//!   3. apaga a malha antiga sem uso e confere a integridade (nenhuma referência
//!      #id órfã e todos os GUIDs iguais ao original).
//! Não mexe em elementos, GUIDs, pavimentos, aberturas, materiais, estilos ou Psets.

use crate::step::{decodificar, Modelo, V};
use crate::util::{mb, FxMap};
use std::collections::BTreeSet;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::time::Instant;

// ----- critério de "placa fina" (palheta/ripa/lâmina) — em METROS -----
const MIN_FACES_ITEM: usize = 1000; // só analisa geometrias com pelo menos N faces
const MIN_TRI_PECA: usize = 500; // peça com menos triângulos já é leve
const ESPESSURA_MAX: f64 = 0.02; // m (placa fina: menor dimensão até 2 cm)
const ALONGAMENTO_MIN: f64 = 5.0; // maior dimensão >= 5x a espessura
const AREA_MIN: f64 = 0.90;
const AREA_MAX: f64 = 1.05; // área da malha / área da caixa
const DESVIO_MAX: f64 = 0.15; // 95% dos vértices a menos de 15% da espessura da face
const SILHUETA_MIN: f64 = 0.98; // contorno visto de frente preenche >= 98% do retângulo

type P3 = [f64; 3];

fn sub(a: P3, b: P3) -> P3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn cross(a: P3, b: P3) -> P3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn dot(a: P3, b: P3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn norm(a: P3) -> f64 {
    dot(a, a).sqrt()
}

/// Autovalores/autovetores de matriz simétrica 3x3 (Jacobi). Colunas de `v` = autovetores,
/// em ordem DECRESCENTE de autovalor (eixo maior, médio, menor).
fn eigh3(m: [[f64; 3]; 3]) -> ([f64; 3], [[f64; 3]; 3]) {
    let mut a = m;
    let mut v = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    for _ in 0..100 {
        let off = a[0][1].abs() + a[0][2].abs() + a[1][2].abs();
        if off < 1e-300 {
            break;
        }
        for (p, q) in [(0usize, 1usize), (0, 2), (1, 2)] {
            if a[p][q].abs() < 1e-300 {
                continue;
            }
            let theta = (a[q][q] - a[p][p]) / (2.0 * a[p][q]);
            let t = theta.signum() / (theta.abs() + (theta * theta + 1.0).sqrt());
            let t = if theta == 0.0 { 1.0 } else { t };
            let c = 1.0 / (t * t + 1.0).sqrt();
            let s = t * c;
            for k in 0..3 {
                let akp = a[k][p];
                let akq = a[k][q];
                a[k][p] = c * akp - s * akq;
                a[k][q] = s * akp + c * akq;
            }
            for k in 0..3 {
                let apk = a[p][k];
                let aqk = a[q][k];
                a[p][k] = c * apk - s * aqk;
                a[q][k] = s * apk + c * aqk;
            }
            for k in 0..3 {
                let vkp = v[k][p];
                let vkq = v[k][q];
                v[k][p] = c * vkp - s * vkq;
                v[k][q] = s * vkp + c * vkq;
            }
        }
    }
    let w = [a[0][0], a[1][1], a[2][2]];
    let mut ord = [0usize, 1, 2];
    ord.sort_by(|&x, &y| w[y].partial_cmp(&w[x]).unwrap_or(std::cmp::Ordering::Equal));
    let mut e = [[0.0; 3]; 3];
    let mut ws = [0.0; 3];
    for (col, &k) in ord.iter().enumerate() {
        ws[col] = w[k];
        for r in 0..3 {
            e[r][col] = v[r][k];
        }
    }
    (ws, e)
}

/// Caixa orientada: (centro, eixos em colunas, lo, hi)
struct Caixa {
    c: P3,
    e: [[f64; 3]; 3],
    lo: P3,
    hi: P3,
}

fn col(e: &[[f64; 3]; 3], k: usize) -> P3 {
    [e[0][k], e[1][k], e[2][k]]
}

fn percentil(mut v: Vec<f64>, q: f64) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = v.len();
    if n == 0 {
        return 0.0;
    }
    let r = q / 100.0 * (n - 1) as f64;
    let lo = r.floor() as usize;
    let hi = (lo + 1).min(n - 1);
    let f = r - lo as f64;
    v[lo] + (v[hi] - v[lo]) * f
}

fn e_placa_fina(p: &[P3], tris: &[[u32; 3]]) -> Option<Caixa> {
    let mut idx: Vec<u32> = tris.iter().flat_map(|t| t.iter().copied()).collect();
    idx.sort_unstable();
    idx.dedup();
    if idx.len() < 8 {
        return None;
    }
    let n = idx.len() as f64;
    let mut c = [0.0; 3];
    for &i in &idx {
        for k in 0..3 {
            c[k] += p[i as usize][k];
        }
    }
    for k in 0..3 {
        c[k] /= n;
    }
    let mut cov = [[0.0; 3]; 3];
    for &i in &idx {
        let x = sub(p[i as usize], c);
        for r in 0..3 {
            for s in 0..3 {
                cov[r][s] += x[r] * x[s];
            }
        }
    }
    for r in 0..3 {
        for s in 0..3 {
            cov[r][s] /= n - 1.0;
        }
    }
    let (_, e) = eigh3(cov);
    let eixos = [col(&e, 0), col(&e, 1), col(&e, 2)];
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    let ls: Vec<P3> = idx
        .iter()
        .map(|&i| {
            let x = sub(p[i as usize], c);
            let l = [dot(x, eixos[0]), dot(x, eixos[1]), dot(x, eixos[2])];
            for k in 0..3 {
                lo[k] = lo[k].min(l[k]);
                hi[k] = hi[k].max(l[k]);
            }
            l
        })
        .collect();
    let ext = sub(hi, lo);
    if !(ext[2] <= ESPESSURA_MAX && ext[0] >= ALONGAMENTO_MIN * ext[2].max(1e-9)) {
        return None;
    }
    let area_box = 2.0 * (ext[0] * ext[1] + ext[1] * ext[2] + ext[0] * ext[2]);
    let area: f64 = tris
        .iter()
        .map(|t| {
            let a = p[t[0] as usize];
            0.5 * norm(cross(sub(p[t[1] as usize], a), sub(p[t[2] as usize], a)))
        })
        .sum();
    let r = area / area_box;
    if !(AREA_MIN..=AREA_MAX).contains(&r) {
        return None;
    }
    let d: Vec<f64> = ls
        .iter()
        .map(|l| {
            let mut m = f64::INFINITY;
            for k in 0..3 {
                m = m.min((l[k] - lo[k]).min(hi[k] - l[k]));
            }
            m
        })
        .collect();
    if percentil(d, 95.0) > DESVIO_MAX * ext[2] {
        return None;
    }
    // o contorno tem que ser retangular: a silhueta vista de frente precisa
    // preencher o retângulo da caixa (senão um vidro em arco viraria retângulo)
    let (mut pos, mut neg) = (0.0, 0.0);
    for t in tris {
        let q: Vec<(f64, f64)> = t
            .iter()
            .map(|&i| {
                let x = sub(p[i as usize], c);
                (dot(x, eixos[0]), dot(x, eixos[1]))
            })
            .collect();
        let s = 0.5
            * ((q[1].0 - q[0].0) * (q[2].1 - q[0].1) - (q[2].0 - q[0].0) * (q[1].1 - q[0].1));
        if s > 0.0 {
            pos += s;
        } else if s < 0.0 {
            neg -= s;
        }
    }
    if f64::max(pos, neg) < SILHUETA_MIN * ext[0] * ext[1] {
        return None;
    }
    Some(Caixa { c, e, lo, hi })
}

/// Faces da caixa em índices de canto (bit0=x, bit1=y, bit2=z no referencial local).
const QUADS: [[usize; 4]; 6] = [
    [0, 2, 6, 4],
    [1, 5, 7, 3],
    [0, 4, 5, 1],
    [2, 3, 7, 6],
    [0, 1, 3, 2],
    [4, 6, 7, 5],
];

/// Real no formato STEP (sempre com ponto decimal).
fn real(x: f64) -> String {
    let x = if x == 0.0 { 0.0 } else { x };
    let mut s = format!("{}", x);
    if !s.contains('.') && !s.contains('e') && !s.contains("inf") && !s.contains("NaN") {
        s.push('.');
    }
    s
}

struct Novos {
    prox: u32,
    buf: Vec<u8>,
}

impl Novos {
    fn criar_caixa(&mut self, cx: &Caixa, escala: f64) -> Vec<u32> {
        let mut cantos = [[0.0; 3]; 8];
        for (k, canto) in cantos.iter_mut().enumerate() {
            let loc = [
                if k & 1 != 0 { cx.hi[0] } else { cx.lo[0] },
                if k & 2 != 0 { cx.hi[1] } else { cx.lo[1] },
                if k & 4 != 0 { cx.hi[2] } else { cx.lo[2] },
            ];
            for r in 0..3 {
                canto[r] = cx.c[r]
                    + cx.e[r][0] * loc[0]
                    + cx.e[r][1] * loc[1]
                    + cx.e[r][2] * loc[2];
            }
        }
        let mut pts = [0u32; 8];
        for (k, c) in cantos.iter().enumerate() {
            let id = self.prox;
            self.prox += 1;
            let _ = writeln!(
                self.buf,
                "#{}=IFCCARTESIANPOINT(({},{},{}));",
                id,
                real(c[0] / escala),
                real(c[1] / escala),
                real(c[2] / escala)
            );
            pts[k] = id;
        }
        let mut centro = [0.0; 3];
        for c in &cantos {
            for r in 0..3 {
                centro[r] += c[r] / 8.0;
            }
        }
        let mut faces = Vec::with_capacity(6);
        for q in QUADS {
            let mut q = q;
            let (a, b, d) = (cantos[q[0]], cantos[q[1]], cantos[q[2]]);
            let n = cross(sub(b, a), sub(d, a));
            let mut meio = [0.0; 3];
            for &i in &q {
                for r in 0..3 {
                    meio[r] += cantos[i][r] / 4.0;
                }
            }
            if dot(n, sub(meio, centro)) < 0.0 {
                q.reverse(); // garante normal para fora
            }
            let lp = self.prox;
            let fb = lp + 1;
            let fc = lp + 2;
            self.prox += 3;
            let _ = writeln!(
                self.buf,
                "#{}=IFCPOLYLOOP((#{},#{},#{},#{}));",
                lp, pts[q[0]], pts[q[1]], pts[q[2]], pts[q[3]]
            );
            let _ = writeln!(self.buf, "#{}=IFCFACEOUTERBOUND(#{},.T.);", fb, lp);
            let _ = writeln!(self.buf, "#{}=IFCFACE((#{}));", fc, fb);
            faces.push(fc);
        }
        faces
    }
}

/// Fator para converter a unidade de comprimento do arquivo em metros.
fn escala_unidade(m: &Modelo) -> (f64, String) {
    let prefixo = |p: &[u8]| -> f64 {
        match p {
            b"MILLI" => 1e-3,
            b"CENTI" => 1e-2,
            b"DECI" => 1e-1,
            b"KILO" => 1e3,
            _ => 1.0,
        }
    };
    let ler = |id: u32| -> Option<(f64, String)> {
        let (t, a) = m.args_id(id)?;
        let e_comp = matches!(a.get(1), Some(V::Enum(x, y)) if m.texto(*x, *y) == b"LENGTHUNIT");
        if !e_comp {
            return None;
        }
        if t == b"IFCSIUNIT" {
            let pre = match a.get(2) {
                Some(V::Enum(x, y)) => m.texto(*x, *y).to_vec(),
                _ => Vec::new(),
            };
            let nome = match pre.as_slice() {
                b"" => "metro",
                b"MILLI" => "milímetro",
                b"CENTI" => "centímetro",
                b"DECI" => "decímetro",
                b"KILO" => "quilômetro",
                _ => "metro (prefixo desconhecido)",
            }
            .to_string();
            return Some((prefixo(&pre), nome));
        }
        if t == b"IFCCONVERSIONBASEDUNIT" {
            let nome = match a.get(2) {
                Some(V::Str(x, y)) => decodificar(m.texto(*x, *y)),
                _ => String::new(),
            };
            let (f, pt) = match nome.to_uppercase().as_str() {
                "FOOT" | "FEET" => (0.3048, "pé"),
                "INCH" => (0.0254, "polegada"),
                _ => return None,
            };
            return Some((f, pt.to_string()));
        }
        None
    };
    for e in &m.ents {
        if m.tipo(e) == b"IFCUNITASSIGNMENT" {
            if let Some(V::Lista(us)) = m.args(e).first() {
                for u in us {
                    if let Some(r) = u.como_ref().and_then(ler) {
                        return r;
                    }
                }
            }
        }
    }
    for e in &m.ents {
        if m.tipo(e) == b"IFCSIUNIT" {
            if let Some(r) = ler(e.id) {
                return r;
            }
        }
    }
    (1.0, "metro (padrão)".into())
}

struct Malha {
    faces: Vec<u32>,
    casca_da_face: Vec<usize>,
    /// ids das entidades (bounds, loops, pontos) de cada face
    partes: Vec<Vec<u32>>,
    p: Vec<P3>,
    t: Vec<[u32; 3]>,
    tf: Vec<u32>,
}

fn cascas(m: &Modelo, tipo: &[u8], a: &[V]) -> Option<Vec<u32>> {
    match tipo {
        b"IFCFACETEDBREP" | b"IFCFACETEDBREPWITHVOIDS" => Some(vec![a.first()?.como_ref()?]),
        b"IFCFACEBASEDSURFACEMODEL" | b"IFCSHELLBASEDSURFACEMODEL" => {
            let v = a.first()?.refs_lista()?;
            // só cascas de faces (IfcConnectedFaceSet e subtipos)
            for &s in &v {
                let t = m.tipo_id(s)?;
                if !matches!(t, b"IFCCLOSEDSHELL" | b"IFCOPENSHELL" | b"IFCCONNECTEDFACESET") {
                    return None;
                }
            }
            Some(v)
        }
        _ => None,
    }
}

fn faces_da_casca(m: &Modelo, s: u32) -> Option<Vec<u32>> {
    let (_, a) = m.args_id(s)?;
    a.first()?.refs_lista()
}

fn ponto(m: &Modelo, id: u32, escala: f64) -> Option<P3> {
    let (t, a) = m.args_id(id)?;
    if t != b"IFCCARTESIANPOINT" {
        return None;
    }
    let V::Lista(c) = a.first()? else { return None };
    let g = |k: usize| -> Option<f64> {
        match c.get(k) {
            Some(V::Num(x)) => Some(*x * escala),
            None => Some(0.0),
            _ => None,
        }
    };
    Some([g(0)?, g(1)?, g(2)?])
}

fn malha(m: &Modelo, cs: &[u32], escala: f64) -> Option<Malha> {
    let mut vmap: FxMap<u32, u32> = FxMap::default();
    let mut ml = Malha {
        faces: Vec::new(),
        casca_da_face: Vec::new(),
        partes: Vec::new(),
        p: Vec::new(),
        t: Vec::new(),
        tf: Vec::new(),
    };
    for (ci, &s) in cs.iter().enumerate() {
        for fc in faces_da_casca(m, s)? {
            let fi = ml.faces.len() as u32;
            ml.faces.push(fc);
            ml.casca_da_face.push(ci);
            let mut partes = Vec::new();
            let (_, fa) = m.args_id(fc)?;
            for b in fa.first()?.refs_lista()? {
                let (_, ba) = m.args_id(b)?;
                let lp = ba.first()?.como_ref()?;
                let orient = match ba.get(1) {
                    Some(V::Enum(x, y)) => m.texto(*x, *y) != b"F",
                    _ => true,
                };
                let (lt, la) = m.args_id(lp)?;
                if lt != b"IFCPOLYLOOP" {
                    return None;
                }
                partes.push(b);
                partes.push(lp);
                let mut idx = Vec::new();
                for pid in la.first()?.refs_lista()? {
                    partes.push(pid);
                    let k = match vmap.get(&pid) {
                        Some(&k) => k,
                        None => {
                            let k = ml.p.len() as u32;
                            ml.p.push(ponto(m, pid, escala)?);
                            vmap.insert(pid, k);
                            k
                        }
                    };
                    idx.push(k);
                }
                if !orient {
                    idx.reverse();
                }
                // contorno externo e furos entram na triangulação em leque só para
                // medir conectividade/área aproximada; furos são raros
                for i in 1..idx.len().saturating_sub(1) {
                    ml.t.push([idx[0], idx[i], idx[i + 1]]);
                    ml.tf.push(fi);
                }
            }
            ml.partes.push(partes);
        }
    }
    Some(ml)
}

/// Componentes conexos (vértices fundidos com 5 casas decimais). Devolve (nº, rótulo por triângulo).
fn componentes(p: &[P3], t: &[[u32; 3]]) -> (usize, Vec<u32>) {
    let mut chave: FxMap<[i64; 3], u32> = FxMap::default();
    let mut vid = vec![0u32; p.len()];
    for (i, q) in p.iter().enumerate() {
        let k = [
            (q[0] * 1e5).round_ties_even() as i64,
            (q[1] * 1e5).round_ties_even() as i64,
            (q[2] * 1e5).round_ties_even() as i64,
        ];
        let n = chave.len() as u32;
        vid[i] = *chave.entry(k).or_insert(n);
    }
    let n = chave.len();
    let mut pai: Vec<u32> = (0..n as u32).collect();
    fn raiz(pai: &mut [u32], mut x: u32) -> u32 {
        while pai[x as usize] != x {
            pai[x as usize] = pai[pai[x as usize] as usize];
            x = pai[x as usize];
        }
        x
    }
    for tr in t {
        let a = raiz(&mut pai, vid[tr[0] as usize]);
        let b = raiz(&mut pai, vid[tr[1] as usize]);
        let c = raiz(&mut pai, vid[tr[2] as usize]);
        pai[b as usize] = a;
        if c != b {
            let c2 = raiz(&mut pai, c);
            let a2 = raiz(&mut pai, a);
            pai[c2 as usize] = a2;
        }
    }
    let mut rot: FxMap<u32, u32> = FxMap::default();
    let mut lab = Vec::with_capacity(t.len());
    for tr in t {
        let r = raiz(&mut pai, vid[tr[0] as usize]);
        let k = rot.len() as u32;
        lab.push(*rot.entry(r).or_insert(k));
    }
    (rot.len(), lab)
}

struct Relato {
    item: u32,
    pecas: usize,
    tri: usize,
}

fn guids(m: &Modelo) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut v: Vec<(Vec<u8>, Vec<u8>)> = m
        .ents
        .iter()
        .filter_map(|e| m.guid(e).map(|g| (g.to_vec(), m.tipo(e).to_vec())))
        .collect();
    v.sort();
    v
}

/// Nomes dos produtos donos de cada item de geometria (só para o relatório).
fn donos(m: &Modelo, itens: &[u32]) -> FxMap<u32, Vec<String>> {
    let alvo: std::collections::HashSet<u32> = itens.iter().copied().collect();
    let mut out: FxMap<u32, Vec<String>> = FxMap::default();
    let itens_rep = |rep: u32| -> Vec<u32> {
        let mut r = Vec::new();
        if let Some((_, a)) = m.args_id(rep) {
            if let Some(v) = a.get(3).and_then(|x| x.refs_lista()) {
                for it in v {
                    if m.tipo_id(it) == Some(b"IFCMAPPEDITEM") {
                        if let Some(src) = m.args_id(it).and_then(|(_, a)| a.first()?.como_ref()) {
                            if let Some(mr) =
                                m.args_id(src).and_then(|(_, a)| a.get(1)?.como_ref())
                            {
                                if let Some((_, ma)) = m.args_id(mr) {
                                    if let Some(v2) = ma.get(3).and_then(|x| x.refs_lista()) {
                                        r.extend(v2);
                                    }
                                }
                            }
                        }
                    } else {
                        r.push(it);
                    }
                }
            }
        }
        r
    };
    for e in &m.ents {
        if m.guid(e).is_none() {
            continue;
        }
        let a = m.args(e);
        let Some(rep) = a.get(6).and_then(|x| x.como_ref()) else { continue };
        if m.tipo_id(rep) != Some(b"IFCPRODUCTDEFINITIONSHAPE") {
            continue;
        }
        let nome = match a.get(2) {
            Some(V::Str(x, y)) => decodificar(m.texto(*x, *y)),
            _ => String::new(),
        };
        let Some(reps) = m.args_id(rep).and_then(|(_, ra)| ra.get(2)?.refs_lista()) else {
            continue;
        };
        for r in reps {
            for it in itens_rep(r) {
                if alvo.contains(&it) {
                    out.entry(it).or_default().push(nome.clone());
                }
            }
        }
    }
    out
}

pub fn executar(original: &Path, preview: bool) -> Result<bool, String> {
    let linha = "=".repeat(90);
    let stem = original
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = original
        .extension()
        .map(|s| format!(".{}", s.to_string_lossy()))
        .unwrap_or_default();
    let saida = original.with_file_name(format!("{}_leve{}", stem, ext));
    let tam_in = mb(original);

    println!("{}", linha);
    println!("LIMPADOR IFC — modo Revit (troca palhetas/ripas super-detalhadas por caixas)");
    println!("Arquivo: {} ({:.1} MB)", original.display(), tam_in);
    println!("{}", linha);
    let t0 = Instant::now();

    println!("\n[1/4] Abrindo...");
    let dados = std::fs::read(original).map_err(|e| format!("Falha ao ler o arquivo: {}", e))?;
    let m = Modelo::carregar(dados)?;
    let guids_antes = guids(&m);
    let (escala, nome_un) = escala_unidade(&m);
    println!(
        "      {} entidades | {} com GUID | unidade: {}",
        m.ents.len(),
        guids_antes.len(),
        nome_un
    );

    println!("\n[2/4] Procurando palhetas/ripas/lâminas super-detalhadas...");
    let mut novos = Novos {
        prox: m.max_id + 1,
        buf: Vec::new(),
    };
    let mut candidatos = vec![false; m.max_id as usize + 1];
    let mut cascas_novas: FxMap<u32, Vec<u32>> = FxMap::default();
    let mut relato: Vec<Relato> = Vec::new();
    let (mut tri_antes, mut tri_depois) = (0usize, 0usize);

    let tipos_item: [&[u8]; 4] = [
        b"IFCFACETEDBREP",
        b"IFCFACETEDBREPWITHVOIDS",
        b"IFCFACEBASEDSURFACEMODEL",
        b"IFCSHELLBASEDSURFACEMODEL",
    ];
    for e in &m.ents {
        let tipo = m.tipo(e);
        if !tipos_item.contains(&tipo) {
            continue;
        }
        let a = m.args(e);
        let Some(cs) = cascas(&m, tipo, &a) else { continue };
        if cs.iter().any(|s| cascas_novas.contains_key(s)) {
            continue; // casca compartilhada já alterada por outro item
        }
        let nfaces: usize = cs
            .iter()
            .map(|&s| faces_da_casca(&m, s).map(|v| v.len()).unwrap_or(0))
            .sum();
        if nfaces < MIN_FACES_ITEM {
            continue;
        }
        let Some(ml) = malha(&m, &cs, escala) else { continue };
        if ml.t.is_empty() {
            continue;
        }
        let (nc, tl) = componentes(&ml.p, &ml.t);
        let mut cnt = vec![0usize; nc];
        for &l in &tl {
            cnt[l as usize] += 1;
        }
        let mut tris_por: FxMap<u32, Vec<[u32; 3]>> = FxMap::default();
        for (ti, &l) in tl.iter().enumerate() {
            if cnt[l as usize] >= MIN_TRI_PECA {
                tris_por.entry(l).or_default().push(ml.t[ti]);
            }
        }
        let mut trocar: Vec<(u32, Caixa)> = Vec::new();
        for ci in 0..nc as u32 {
            if let Some(ts) = tris_por.get(&ci) {
                if let Some(b) = e_placa_fina(&ml.p, ts) {
                    trocar.push((ci, b));
                }
            }
        }
        if trocar.is_empty() {
            continue;
        }
        let tri_rem: usize = trocar.iter().map(|(ci, _)| cnt[*ci as usize]).sum();
        tri_antes += tri_rem;
        tri_depois += 12 * trocar.len();
        relato.push(Relato {
            item: e.id,
            pecas: trocar.len(),
            tri: tri_rem,
        });
        if preview {
            continue;
        }
        // componente de cada face (pelo 1º triângulo dela)
        let mut comp_face = vec![u32::MAX; ml.faces.len()];
        for ti in (0..ml.tf.len()).rev() {
            comp_face[ml.tf[ti] as usize] = tl[ti];
        }
        let e_trocar: FxMap<u32, usize> =
            trocar.iter().enumerate().map(|(k, (ci, _))| (*ci, k)).collect();
        let mut novas: Vec<Vec<u32>> = vec![Vec::new(); cs.len()];
        let mut casca_do_comp: FxMap<u32, usize> = FxMap::default();
        for (fi, &fc) in ml.faces.iter().enumerate() {
            let ci = comp_face[fi];
            if e_trocar.contains_key(&ci) {
                casca_do_comp.entry(ci).or_insert(ml.casca_da_face[fi]);
                candidatos[fc as usize] = true;
                for &x in &ml.partes[fi] {
                    if (x as usize) < candidatos.len() {
                        candidatos[x as usize] = true;
                    }
                }
            } else {
                novas[ml.casca_da_face[fi]].push(fc);
            }
        }
        for (ci, cx) in &trocar {
            let k = casca_do_comp[ci];
            let fs = novos.criar_caixa(cx, escala);
            novas[k].extend(fs);
        }
        for (k, &s) in cs.iter().enumerate() {
            cascas_novas.insert(s, std::mem::take(&mut novas[k]));
        }
    }

    relato.sort_by(|a, b| b.tri.cmp(&a.tri));
    let ids: Vec<u32> = relato.iter().map(|r| r.item).collect();
    let dn = donos(&m, &ids);
    for r in &relato {
        let lista = dn.get(&r.item).cloned().unwrap_or_default();
        let nomes: BTreeSet<String> = lista
            .iter()
            .filter(|n| !n.is_empty())
            .map(|n| n.rsplit_once(':').map(|x| x.0.to_string()).unwrap_or(n.clone()))
            .collect();
        let txt: String = nomes
            .into_iter()
            .collect::<Vec<_>>()
            .join(", ")
            .chars()
            .take(60)
            .collect();
        println!(
            "      #{:<8} {:>6} peças -> caixa  ({:>8} tri a menos)  {} x{}",
            r.item,
            r.pecas,
            r.tri as i64 - 12 * r.pecas as i64,
            txt,
            lista.len()
        );
    }
    println!(
        "      TOTAL: {} triângulos -> {} (no arquivo; no Revit multiplica por instância)",
        tri_antes, tri_depois
    );
    if preview {
        println!("\n[PRÉVIA] nada escrito.");
        return Ok(true);
    }
    if relato.is_empty() {
        println!("\nNada para simplificar neste arquivo: nenhum arquivo gerado.");
        return Ok(true);
    }

    println!("\n[3/4] Gravando e limpando malha sem uso...");
    // alcance: tudo que não é candidato fica; candidato só fica se alguém usa
    let mut vivo = vec![false; m.max_id as usize + 1];
    let mut pilha: Vec<u32> = Vec::new();
    let marcar = |r: u32, vivo: &mut Vec<bool>, pilha: &mut Vec<u32>| {
        let r = r as usize;
        if r < candidatos.len() && candidatos[r] && !vivo[r] {
            vivo[r] = true;
            pilha.push(r as u32);
        }
    };
    for e in &m.ents {
        if candidatos[e.id as usize] {
            continue;
        }
        vivo[e.id as usize] = true;
        if let Some(fs) = cascas_novas.get(&e.id) {
            for &f in fs {
                marcar(f, &mut vivo, &mut pilha);
            }
        } else {
            m.refs(e, |r| marcar(r, &mut vivo, &mut pilha));
        }
    }
    while let Some(x) = pilha.pop() {
        if let Some(e) = m.ent(x) {
            m.refs(e, |r| marcar(r, &mut vivo, &mut pilha));
        }
    }
    let mut apagados = 0usize;
    {
        let f = File::create(&saida)
            .map_err(|e| format!("Não consegui criar '{}': {}", saida.display(), e))?;
        let mut w = BufWriter::with_capacity(1 << 22, f);
        let mut grava = || -> std::io::Result<()> {
            w.write_all(&m.d[..m.ini_dados])?;
            for e in &m.ents {
                if !vivo[e.id as usize] {
                    apagados += 1;
                    continue;
                }
                if let Some(fs) = cascas_novas.get(&e.id) {
                    write!(w, "#{}={}((", e.id, String::from_utf8_lossy(m.tipo(e)))?;
                    for (k, f) in fs.iter().enumerate() {
                        if k > 0 {
                            w.write_all(b",")?;
                        }
                        write!(w, "#{}", f)?;
                    }
                    w.write_all(b"));\n")?;
                } else {
                    w.write_all(&m.d[e.ini..e.fim])?;
                    w.write_all(b"\n")?;
                }
            }
            w.write_all(&novos.buf)?;
            w.write_all(&m.d[m.fim_dados..])?;
            w.flush()
        };
        grava().map_err(|e| format!("Falha ao gravar '{}': {}", saida.display(), e))?;
    }
    println!("      {} entidades antigas removidas", apagados);
    drop(m);

    println!("\n[4/4] Conferindo o arquivo final...");
    let dados = std::fs::read(&saida).map_err(|e| format!("Falha ao reler a saída: {}", e))?;
    let g = Modelo::carregar(dados).map_err(|e| format!("Arquivo gerado inválido: {}", e))?;
    let mut orfas: Vec<u32> = Vec::new();
    for e in &g.ents {
        g.refs(e, |r| {
            if g.ent(r).is_none() {
                orfas.push(r);
            }
        });
    }
    if !orfas.is_empty() {
        orfas.sort_unstable();
        orfas.dedup();
        let ex: Vec<String> = orfas.iter().take(10).map(|o| format!("#{}", o)).collect();
        println!("[FALHA] {} referências órfãs! ex.: {}", orfas.len(), ex.join(", "));
        return Ok(false);
    }
    let guids_depois = guids(&g);
    if guids_depois != guids_antes {
        println!(
            "[FALHA] GUIDs diferentes do original ({} antes, {} depois)",
            guids_antes.len(),
            guids_depois.len()
        );
        return Ok(false);
    }
    println!(
        "      integridade OK, {} GUIDs idênticos ao original, nenhuma referência órfã",
        guids_depois.len()
    );
    let tam_out = mb(&saida);
    println!("\n{}", linha);
    println!("Original : {:.1} MB", tam_in);
    println!(
        "Final    : {:.1} MB  ({})",
        tam_out,
        saida.file_name().unwrap().to_string_lossy()
    );
    println!(
        "Redução  : {:.1}%   tempo: {:.0}s",
        100.0 * (1.0 - tam_out / tam_in.max(1e-9)),
        t0.elapsed().as_secs_f64()
    );
    println!("{}", linha);
    println!("Importe no Revit: {}", saida.display());
    Ok(true)
}
