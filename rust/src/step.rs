//! Leitor mínimo de arquivos STEP/IFC (ISO 10303-21) carregados na memória.
//! Indexa as entidades da seção DATA e interpreta os argumentos sob demanda.

use crate::util::{digitos_u32, ws};

pub struct Ent {
    pub id: u32,
    /// início ('#') e fim (logo após o ';') no buffer
    pub ini: usize,
    pub fim: usize,
    /// nome do tipo
    pub t0: usize,
    pub t1: usize,
    /// posição do '(' que abre os argumentos
    pub par: usize,
}

pub struct Modelo {
    pub d: Vec<u8>,
    pub ents: Vec<Ent>,
    /// id -> índice em `ents` + 1 (0 = não existe)
    pub pos: Vec<u32>,
    /// onde termina o cabeçalho (início da 1ª entidade ou do ENDSEC)
    pub ini_dados: usize,
    /// onde começa o ENDSEC da seção DATA
    pub fim_dados: usize,
    pub max_id: u32,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub enum V {
    Ref(u32),
    /// conteúdo bruto entre as aspas (ainda codificado)
    Str(usize, usize),
    /// texto entre os pontos (ex.: T, F, LENGTHUNIT)
    Enum(usize, usize),
    Num(f64),
    Nulo,
    Estrela,
    Lista(Vec<V>),
    Tipado(usize, usize, Vec<V>),
    Outro,
}

fn pular(d: &[u8], mut i: usize) -> usize {
    loop {
        while i < d.len() && ws(d[i]) {
            i += 1;
        }
        if i + 1 < d.len() && d[i] == b'/' && d[i + 1] == b'*' {
            match d[i + 2..].windows(2).position(|w| w == b"*/") {
                Some(p) => i = i + 2 + p + 2,
                None => return d.len(),
            }
            continue;
        }
        return i;
    }
}

/// Pula uma string STEP começando no apóstrofo de abertura; devolve a posição após o fechamento.
fn pular_string(d: &[u8], mut i: usize) -> usize {
    i += 1;
    while i < d.len() {
        if d[i] == b'\'' {
            if i + 1 < d.len() && d[i + 1] == b'\'' {
                i += 2;
                continue;
            }
            return i + 1;
        }
        i += 1;
    }
    d.len()
}

impl Modelo {
    pub fn carregar(d: Vec<u8>) -> Result<Modelo, String> {
        // localiza "DATA;" no início de uma linha/após espaço
        let mut p = None;
        let mut s = 0;
        while let Some(k) = d[s..].windows(5).position(|w| w == b"DATA;") {
            let k = s + k;
            if k == 0 || ws(d[k - 1]) || d[k - 1] == b';' {
                p = Some(k);
                break;
            }
            s = k + 5;
        }
        let Some(p) = p else {
            return Err("não encontrei a seção DATA; o arquivo não parece ser um IFC válido".into());
        };
        let mut i = p + 5;
        let mut ents: Vec<Ent> = Vec::with_capacity(d.len() / 60);
        let mut max_id = 0u32;
        let mut ini_dados = None;
        let fim_dados;
        loop {
            i = pular(&d, i);
            if i >= d.len() {
                return Err("arquivo terminou sem o ENDSEC da seção DATA (arquivo cortado?)".into());
            }
            if d[i] == b'#' {
                let ini = i;
                if ini_dados.is_none() {
                    ini_dados = Some(ini);
                }
                let mut j = i + 1;
                while j < d.len() && d[j].is_ascii_digit() {
                    j += 1;
                }
                let id = digitos_u32(&d[i + 1..j]);
                j = pular(&d, j);
                if j >= d.len() || d[j] != b'=' {
                    return Err(format!("entidade #{} malformada (byte {})", id, ini));
                }
                j = pular(&d, j + 1);
                let t0 = j;
                while j < d.len() && (d[j].is_ascii_alphanumeric() || d[j] == b'_') {
                    j += 1;
                }
                let t1 = j;
                j = pular(&d, j);
                if j >= d.len() || d[j] != b'(' {
                    return Err(format!("entidade #{} malformada (byte {})", id, ini));
                }
                let par = j;
                // vai até o ';' fora de strings
                while j < d.len() && d[j] != b';' {
                    if d[j] == b'\'' {
                        j = pular_string(&d, j);
                    } else {
                        j += 1;
                    }
                }
                if j >= d.len() {
                    return Err(format!("entidade #{} sem ';' final (arquivo cortado?)", id));
                }
                if id > max_id {
                    max_id = id;
                }
                ents.push(Ent {
                    id,
                    ini,
                    fim: j + 1,
                    t0,
                    t1,
                    par,
                });
                i = j + 1;
            } else if d[i..].starts_with(b"ENDSEC") {
                fim_dados = i;
                if ini_dados.is_none() {
                    ini_dados = Some(i);
                }
                break;
            } else {
                return Err(format!("conteúdo inesperado na seção DATA (byte {})", i));
            }
        }
        let mut pos = vec![0u32; max_id as usize + 1];
        for (k, e) in ents.iter().enumerate() {
            if pos[e.id as usize] != 0 {
                return Err(format!("id #{} definido duas vezes", e.id));
            }
            pos[e.id as usize] = k as u32 + 1;
        }
        Ok(Modelo {
            d,
            ents,
            pos,
            ini_dados: ini_dados.unwrap(),
            fim_dados,
            max_id,
        })
    }

    #[inline]
    pub fn ent(&self, id: u32) -> Option<&Ent> {
        let k = *self.pos.get(id as usize)?;
        if k == 0 {
            None
        } else {
            Some(&self.ents[k as usize - 1])
        }
    }

    #[inline]
    pub fn tipo(&self, e: &Ent) -> &[u8] {
        &self.d[e.t0..e.t1]
    }

    pub fn tipo_id(&self, id: u32) -> Option<&[u8]> {
        self.ent(id).map(|e| self.tipo(e))
    }

    pub fn args(&self, e: &Ent) -> Vec<V> {
        let mut i = e.par;
        match valor(&self.d, &mut i) {
            V::Lista(v) => v,
            _ => Vec::new(),
        }
    }

    pub fn args_id(&self, id: u32) -> Option<(&[u8], Vec<V>)> {
        let e = self.ent(id)?;
        Some((self.tipo(e), self.args(e)))
    }

    /// Chama f(id) para cada referência #id da entidade (ignora o conteúdo de strings).
    pub fn refs(&self, e: &Ent, mut f: impl FnMut(u32)) {
        let d = &self.d;
        let mut i = e.par;
        let fim = e.fim;
        while i < fim {
            let c = d[i];
            if c == b'\'' {
                i = pular_string(d, i);
            } else if c == b'#' {
                let a = i + 1;
                let mut j = a;
                while j < fim && d[j].is_ascii_digit() {
                    j += 1;
                }
                if j > a {
                    f(digitos_u32(&d[a..j]));
                }
                i = j.max(i + 1);
            } else {
                i += 1;
            }
        }
    }

    /// GlobalId (1º argumento string de 22 caracteres), se houver.
    pub fn guid(&self, e: &Ent) -> Option<&[u8]> {
        let d = &self.d;
        let i = pular(d, e.par + 1);
        if i < d.len() && d[i] == b'\'' {
            let z = pular_string(d, i);
            if z - i == 24 {
                return Some(&d[i + 1..z - 1]);
            }
        }
        None
    }

    pub fn texto(&self, a: usize, b: usize) -> &[u8] {
        &self.d[a..b]
    }
}

/// Interpreta um valor STEP a partir de d[*i].
pub fn valor(d: &[u8], i: &mut usize) -> V {
    *i = pular(d, *i);
    if *i >= d.len() {
        return V::Outro;
    }
    let c = d[*i];
    match c {
        b'#' => {
            let a = *i + 1;
            let mut j = a;
            while j < d.len() && d[j].is_ascii_digit() {
                j += 1;
            }
            *i = j;
            V::Ref(digitos_u32(&d[a..j]))
        }
        b'\'' => {
            let a = *i + 1;
            let z = pular_string(d, *i);
            *i = z;
            V::Str(a, z.saturating_sub(1).max(a))
        }
        b'.' => {
            let a = *i + 1;
            let mut j = a;
            while j < d.len() && d[j] != b'.' {
                j += 1;
            }
            *i = (j + 1).min(d.len());
            V::Enum(a, j)
        }
        b'$' => {
            *i += 1;
            V::Nulo
        }
        b'*' => {
            *i += 1;
            V::Estrela
        }
        b'"' => {
            let mut j = *i + 1;
            while j < d.len() && d[j] != b'"' {
                j += 1;
            }
            *i = (j + 1).min(d.len());
            V::Outro
        }
        b'(' => {
            *i += 1;
            let mut v = Vec::new();
            loop {
                *i = pular(d, *i);
                if *i >= d.len() {
                    break;
                }
                if d[*i] == b')' {
                    *i += 1;
                    break;
                }
                v.push(valor(d, i));
                *i = pular(d, *i);
                if *i < d.len() && d[*i] == b',' {
                    *i += 1;
                }
            }
            V::Lista(v)
        }
        c if c.is_ascii_alphabetic() => {
            let a = *i;
            let mut j = a;
            while j < d.len() && (d[j].is_ascii_alphanumeric() || d[j] == b'_') {
                j += 1;
            }
            let z = j;
            *i = pular(d, j);
            if *i < d.len() && d[*i] == b'(' {
                if let V::Lista(v) = valor(d, i) {
                    return V::Tipado(a, z, v);
                }
            }
            V::Outro
        }
        _ => {
            let a = *i;
            let mut j = a;
            while j < d.len() && matches!(d[j], b'0'..=b'9' | b'+' | b'-' | b'.' | b'e' | b'E') {
                j += 1;
            }
            *i = j.max(a + 1);
            std::str::from_utf8(&d[a..j])
                .ok()
                .and_then(|s| s.parse::<f64>().ok())
                .map(V::Num)
                .unwrap_or(V::Outro)
        }
    }
}

impl V {
    pub fn como_ref(&self) -> Option<u32> {
        if let V::Ref(r) = self {
            Some(*r)
        } else {
            None
        }
    }
    pub fn refs_lista(&self) -> Option<Vec<u32>> {
        if let V::Lista(v) = self {
            v.iter().map(|x| x.como_ref()).collect()
        } else {
            None
        }
    }
}

/// Decodifica uma string STEP (\X2\..\X0\, \X\hh, \S\c, '') para exibição.
pub fn decodificar(s: &[u8]) -> String {
    let mut out = String::new();
    let mut i = 0;
    let hex = |b: &[u8]| -> Option<u32> { u32::from_str_radix(std::str::from_utf8(b).ok()?, 16).ok() };
    while i < s.len() {
        if s[i] == b'\'' && i + 1 < s.len() && s[i + 1] == b'\'' {
            out.push('\'');
            i += 2;
        } else if s[i..].starts_with(b"\\X2\\") {
            i += 4;
            let mut u16s = Vec::new();
            while i + 4 <= s.len() && !s[i..].starts_with(b"\\X0\\") {
                match hex(&s[i..i + 4]) {
                    Some(v) => u16s.push(v as u16),
                    None => break,
                }
                i += 4;
            }
            out.push_str(&String::from_utf16_lossy(&u16s));
            if s[i..].starts_with(b"\\X0\\") {
                i += 4;
            }
        } else if s[i..].starts_with(b"\\X\\") && i + 5 <= s.len() {
            if let Some(v) = hex(&s[i + 3..i + 5]) {
                out.push(char::from_u32(v).unwrap_or('?'));
            }
            i += 5;
        } else if s[i..].starts_with(b"\\S\\") && i + 3 < s.len() {
            out.push(char::from_u32(s[i + 3] as u32 + 128).unwrap_or('?'));
            i += 4;
        } else {
            // resto: UTF-8 (ou ASCII)
            let mut j = i + 1;
            while j < s.len() && s[j] != b'\\' && s[j] != b'\'' {
                j += 1;
            }
            out.push_str(&String::from_utf8_lossy(&s[i..j]));
            i = j;
        }
    }
    out
}
