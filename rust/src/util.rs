//! Utilidades comuns: hash rápido, tamanho de arquivo, varredura de referências #id.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::path::Path;

/// Hasher simples e rápido (estilo FxHash). Não precisa ser resistente a ataque.
#[derive(Default, Clone, Copy)]
pub struct Fx(u64);

const K: u64 = 0x517c_c1b7_2722_0a95;

impl Fx {
    #[inline]
    fn add(&mut self, v: u64) {
        self.0 = (self.0.rotate_left(5) ^ v).wrapping_mul(K);
    }
}

impl Hasher for Fx {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let mut ch = bytes.chunks_exact(8);
        for c in &mut ch {
            self.add(u64::from_le_bytes(c.try_into().unwrap()));
        }
        let r = ch.remainder();
        if !r.is_empty() {
            let mut b = [0u8; 8];
            b[..r.len()].copy_from_slice(r);
            self.add(u64::from_le_bytes(b) ^ ((r.len() as u64) << 56));
        }
    }
    #[inline]
    fn write_u8(&mut self, i: u8) {
        self.add(i as u64);
    }
    #[inline]
    fn write_u32(&mut self, i: u32) {
        self.add(i as u64);
    }
    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.add(i);
    }
    #[inline]
    fn write_i64(&mut self, i: i64) {
        self.add(i as u64);
    }
    #[inline]
    fn write_usize(&mut self, i: usize) {
        self.add(i as u64);
    }
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }
}

pub type FxMap<K, V> = HashMap<K, V, BuildHasherDefault<Fx>>;

/// Tamanho do arquivo em MB (0.0 se não existir).
pub fn mb(p: &Path) -> f64 {
    std::fs::metadata(p)
        .map(|m| m.len() as f64 / 1024.0 / 1024.0)
        .unwrap_or(0.0)
}

/// Converte uma sequência de dígitos ASCII em u32 (satura em u32::MAX).
#[inline]
pub fn digitos_u32(d: &[u8]) -> u32 {
    let mut v: u64 = 0;
    for &c in d {
        v = v * 10 + (c - b'0') as u64;
        if v > u32::MAX as u64 {
            return u32::MAX;
        }
    }
    v as u32
}

/// Equivalente ao regex `#(\d+)`: chama `f(id, inicio, fim)` para cada referência
/// (inicio = posição do '#', fim = depois do último dígito). Não olha strings.
#[inline]
pub fn cada_ref(s: &[u8], mut f: impl FnMut(u32, usize, usize)) {
    let n = s.len();
    let mut i = 0;
    while i < n {
        if s[i] == b'#' {
            let ini = i;
            let mut j = i + 1;
            while j < n && s[j].is_ascii_digit() {
                j += 1;
            }
            if j > i + 1 {
                f(digitos_u32(&s[i + 1..j]), ini, j);
                i = j;
                continue;
            }
        }
        i += 1;
    }
}

/// Espaço em branco no sentido do `\s` do Python (ASCII).
#[inline]
pub fn ws(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

/// Encontra `agulha` em `palheiro` ignorando maiúsculas/minúsculas (ASCII).
pub fn contem_ci(palheiro: &[u8], agulha: &[u8]) -> bool {
    if agulha.is_empty() || palheiro.len() < agulha.len() {
        return agulha.is_empty();
    }
    palheiro
        .windows(agulha.len())
        .any(|w| w.eq_ignore_ascii_case(agulha))
}

pub fn achar(palheiro: &[u8], agulha: &[u8]) -> Option<usize> {
    if agulha.is_empty() || palheiro.len() < agulha.len() {
        return None;
    }
    palheiro.windows(agulha.len()).position(|w| w == agulha)
}
