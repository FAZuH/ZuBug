// CVSS scoring (2.0, 3.0, 3.1, 4.0) with exact arithmetic only: no float
// scoring paths. Equations follow the FIRST specifications (v2.0 guide,
// v3.0/v3.1 equations, v4.0 macro-vector tables from the FIRST v4.0
// calculator's cvss_lookup.js, specification section 8.3).

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::ops::{Add, Mul, Sub};

use serde_json::{Map, Value};

use crate::util::*;

// Exact decimal: sign + little-endian decimal digits + scale (fractional
// digits). Invariants: most-significant digit non-zero unless the value is
// zero; zero has neg=false. Scale is always >= 0 (no division is needed for
// 2.0/3.x; 4.0 uses Rat below).

#[derive(Clone, Debug)]
struct Dec {
    neg: bool,
    digits: Vec<u8>,
    scale: i32,
}

fn norm(mut digits: Vec<u8>, neg: bool, scale: i32) -> Dec {
    while digits.len() > 1 && *digits.last().unwrap() == 0 {
        digits.pop();
    }
    if digits.is_empty() || digits.iter().all(|d| *d == 0) {
        return Dec {
            neg: false,
            digits: vec![0],
            scale,
        };
    }
    Dec { neg, digits, scale }
}

fn cmp_mag(a: &[u8], b: &[u8]) -> Ordering {
    if a.len() != b.len() {
        return a.len().cmp(&b.len());
    }
    for i in (0..a.len()).rev() {
        if a[i] != b[i] {
            return a[i].cmp(&b[i]);
        }
    }
    Ordering::Equal
}

fn add_mag(a: &[u8], b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(a.len().max(b.len()) + 1);
    let mut carry = 0u8;
    for i in 0..a.len().max(b.len()) {
        let s = a.get(i).cloned().unwrap_or(0) + b.get(i).cloned().unwrap_or(0) + carry;
        out.push(s % 10);
        carry = s / 10;
    }
    if carry > 0 {
        out.push(carry);
    }
    out
}

fn sub_mag(a: &[u8], b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(a.len());
    let mut borrow: i16 = 0;
    for i in 0..a.len() {
        let mut d = a[i] as i16 - b.get(i).cloned().unwrap_or(0) as i16 - borrow;
        if d < 0 {
            d += 10;
            borrow = 1;
        } else {
            borrow = 0;
        }
        out.push(d as u8);
    }
    out
}

fn mul_mag(a: &[u8], b: &[u8]) -> Vec<u8> {
    if a.iter().all(|d| *d == 0) || b.iter().all(|d| *d == 0) {
        return vec![0];
    }
    let mut acc = vec![0u32; a.len() + b.len() + 1];
    for (i, x) in a.iter().enumerate() {
        for (j, y) in b.iter().enumerate() {
            acc[i + j] += *x as u32 * *y as u32;
        }
    }
    let mut out = Vec::with_capacity(acc.len());
    let mut carry = 0u32;
    for v in acc {
        let t = v + carry;
        out.push((t % 10) as u8);
        carry = t / 10;
    }
    while carry > 0 {
        out.push((carry % 10) as u8);
        carry /= 10;
    }
    out
}

fn mul_pow10(digits: &[u8], k: usize) -> Vec<u8> {
    if digits.iter().all(|d| *d == 0) {
        return vec![0];
    }
    let mut out = vec![0u8; k];
    out.extend_from_slice(digits);
    out
}

impl Dec {
    fn parse(s: &str) -> Dec {
        let (neg, s) = match s.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, s),
        };
        let (int_part, frac_part) = match s.split_once('.') {
            Some((a, b)) => (a, b),
            None => (s, ""),
        };
        let mut digits: Vec<u8> = Vec::new();
        for c in frac_part.chars().rev() {
            digits.push(c.to_digit(10).unwrap() as u8);
        }
        for c in int_part.chars().rev() {
            digits.push(c.to_digit(10).unwrap() as u8);
        }
        if digits.is_empty() {
            digits.push(0);
        }
        norm(digits, neg, frac_part.len() as i32)
    }

    fn int(v: i64) -> Dec {
        Dec::parse(&v.to_string())
    }

    fn zero() -> Dec {
        Dec {
            neg: false,
            digits: vec![0],
            scale: 0,
        }
    }

    fn is_zero(&self) -> bool {
        self.digits.iter().all(|d| *d == 0)
    }

    fn aligned(&self, other: &Dec) -> (Vec<u8>, Vec<u8>, i32) {
        let scale = self.scale.max(other.scale);
        (
            mul_pow10(&self.digits, (scale - self.scale) as usize),
            mul_pow10(&other.digits, (scale - other.scale) as usize),
            scale,
        )
    }

    fn cmp_dec(&self, other: &Dec) -> Ordering {
        if self.neg != other.neg {
            return if self.neg {
                Ordering::Less
            } else {
                Ordering::Greater
            };
        }
        let (a, b, _) = self.aligned(other);
        let m = cmp_mag(&a, &b);
        if self.neg {
            m.reverse()
        } else {
            m
        }
    }

    fn quantize(&self, dp: i32) -> Dec {
        if self.scale <= dp {
            let d = mul_pow10(&self.digits, (dp - self.scale) as usize);
            return norm(d, self.neg, dp);
        }
        let drop = (self.scale - dp) as usize;
        let mut kept: Vec<u8> = if self.digits.len() > drop {
            self.digits[drop..].to_vec()
        } else {
            vec![0]
        };
        let dropped_ms = if drop >= 1 && self.digits.len() >= drop {
            self.digits[drop - 1]
        } else {
            0
        };
        if dropped_ms >= 5 {
            kept = add_mag(&kept, &[1]);
        }
        norm(kept, self.neg, dp)
    }

    fn ceil_to(&self, dp: i32) -> Dec {
        if self.scale <= dp {
            let d = mul_pow10(&self.digits, (dp - self.scale) as usize);
            return norm(d, self.neg, dp);
        }
        let drop = (self.scale - dp) as usize;
        let mut kept: Vec<u8> = if self.digits.len() > drop {
            self.digits[drop..].to_vec()
        } else {
            vec![0]
        };
        let any_dropped_nonzero = self.digits.iter().take(drop).any(|d| *d != 0);
        if any_dropped_nonzero && !self.neg {
            kept = add_mag(&kept, &[1]);
        }
        norm(kept, self.neg, dp)
    }

    fn pow(&self, mut e: u32) -> Dec {
        let mut result = Dec::int(1);
        let mut base = self.clone();
        while e > 0 {
            if e % 2 == 1 {
                result = result * base.clone();
            }
            e /= 2;
            if e > 0 {
                base = base.clone() * base;
            }
        }
        result
    }

    fn to_tenths(&self) -> i64 {
        let d = self.quantize(1);
        let mut v: i64 = 0;
        for digit in d.digits.iter().rev() {
            v = v * 10 + *digit as i64;
        }
        if d.neg {
            -v
        } else {
            v
        }
    }
}

impl Add for Dec {
    type Output = Dec;
    fn add(self, other: Dec) -> Dec {
        let (a, b, scale) = self.aligned(&other);
        if self.neg == other.neg {
            norm(add_mag(&a, &b), self.neg, scale)
        } else {
            match cmp_mag(&a, &b) {
                Ordering::Greater => norm(sub_mag(&a, &b), self.neg, scale),
                Ordering::Less => norm(sub_mag(&b, &a), other.neg, scale),
                Ordering::Equal => Dec::zero(),
            }
        }
    }
}

impl Sub for Dec {
    type Output = Dec;
    fn sub(self, mut other: Dec) -> Dec {
        if !other.is_zero() {
            other.neg = !other.neg;
        }
        self + other
    }
}

impl Mul for Dec {
    type Output = Dec;
    fn mul(self, other: Dec) -> Dec {
        norm(
            mul_mag(&self.digits, &other.digits),
            self.neg != other.neg,
            self.scale + other.scale,
        )
    }
}

fn dec_min(a: Dec, b: Dec) -> Dec {
    if a.cmp_dec(&b) == Ordering::Greater {
        b
    } else {
        a
    }
}

fn dec_max(a: Dec, b: Dec) -> Dec {
    if a.cmp_dec(&b) == Ordering::Less {
        b
    } else {
        a
    }
}

fn table_dec(table: &[(&str, &str)], value: &str) -> Dec {
    let s = table
        .iter()
        .find(|(k, _)| *k == value)
        .map(|(_, v)| *v)
        .expect("validated metric value");
    Dec::parse(s)
}

// Exact rational for CVSS 4.0 interpolation (i128 is ample: denominators
// are products of small depths and 10).

fn gcd128(mut a: i128, mut b: i128) -> i128 {
    while b != 0 {
        let t = b;
        b = a % b;
        a = t;
    }
    a.abs()
}

#[derive(Clone, Copy)]
struct Rat {
    num: i128,
    den: i128,
}

impl Rat {
    fn new(num: i128, den: i128) -> Rat {
        let g = gcd128(num, den);
        let (mut n, mut d) = (num / g, den / g);
        if d < 0 {
            n = -n;
            d = -d;
        }
        Rat { num: n, den: d }
    }

    fn from_tenths_str(s: &str) -> Rat {
        let (negative, digits) = match s.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, s),
        };
        let magnitude = match digits.split_once('.') {
            Some((a, b)) => {
                let whole: i128 = if a.is_empty() { 0 } else { a.parse().unwrap() };
                let frac: i128 = b.parse().unwrap();
                let scale = 10i128.pow(b.len() as u32);
                Rat::new(whole * scale + frac, scale)
            }
            None => Rat::new(digits.parse().unwrap(), 1),
        };
        if negative {
            Rat::new(-magnitude.num, magnitude.den)
        } else {
            magnitude
        }
    }

    fn add(self, o: Rat) -> Rat {
        Rat::new(self.num * o.den + o.num * self.den, self.den * o.den)
    }

    fn sub(self, o: Rat) -> Rat {
        self.add(Rat {
            num: -o.num,
            den: o.den,
        })
    }

    fn mul_rat(self, o: Rat) -> Rat {
        Rat::new(self.num * o.num, self.den * o.den)
    }

    fn div_int(self, d: i128) -> Rat {
        Rat::new(self.num, self.den * d)
    }

    fn cmp_rat(self, o: Rat) -> Ordering {
        (self.num * o.den).cmp(&(o.num * self.den))
    }
}

// Vector parsing

const CVSS20_METRICS: &[(&str, &[&str])] = &[
    ("AV", &["L", "A", "N"]),
    ("AC", &["H", "M", "L"]),
    ("Au", &["M", "S", "N"]),
    ("C", &["N", "P", "C"]),
    ("I", &["N", "P", "C"]),
    ("A", &["N", "P", "C"]),
    ("E", &["U", "POC", "F", "H", "ND"]),
    ("RL", &["OF", "TF", "W", "U", "ND"]),
    ("RC", &["UC", "UR", "C", "ND"]),
    ("CDP", &["N", "L", "LM", "MH", "H", "ND"]),
    ("TD", &["N", "L", "M", "H", "ND"]),
    ("CR", &["L", "M", "H", "ND"]),
    ("IR", &["L", "M", "H", "ND"]),
    ("AR", &["L", "M", "H", "ND"]),
];
const CVSS3_METRICS: &[(&str, &[&str])] = &[
    ("AV", &["N", "A", "L", "P"]),
    ("AC", &["L", "H"]),
    ("PR", &["N", "L", "H"]),
    ("UI", &["N", "R"]),
    ("S", &["U", "C"]),
    ("C", &["N", "L", "H"]),
    ("I", &["N", "L", "H"]),
    ("A", &["N", "L", "H"]),
    ("E", &["X", "H", "F", "P", "U"]),
    ("RL", &["X", "U", "W", "T", "O"]),
    ("RC", &["X", "U", "R", "C"]),
    ("CR", &["X", "H", "M", "L"]),
    ("IR", &["X", "H", "M", "L"]),
    ("AR", &["X", "H", "M", "L"]),
    ("MAV", &["X", "N", "A", "L", "P"]),
    ("MAC", &["X", "L", "H"]),
    ("MPR", &["X", "N", "L", "H"]),
    ("MUI", &["X", "N", "R"]),
    ("MS", &["X", "U", "C"]),
    ("MC", &["X", "N", "L", "H"]),
    ("MI", &["X", "N", "L", "H"]),
    ("MA", &["X", "N", "L", "H"]),
];
const CVSS40_METRICS: &[(&str, &[&str])] = &[
    ("AV", &["N", "A", "L", "P"]),
    ("AC", &["L", "H"]),
    ("AT", &["N", "P"]),
    ("PR", &["N", "L", "H"]),
    ("UI", &["N", "P", "A"]),
    ("VC", &["H", "L", "N"]),
    ("VI", &["H", "L", "N"]),
    ("VA", &["H", "L", "N"]),
    ("SC", &["H", "L", "N"]),
    ("SI", &["H", "L", "N"]),
    ("SA", &["H", "L", "N"]),
    ("E", &["X", "A", "P", "U"]),
    ("CR", &["X", "H", "M", "L"]),
    ("IR", &["X", "H", "M", "L"]),
    ("AR", &["X", "H", "M", "L"]),
    ("MAV", &["X", "N", "A", "L", "P"]),
    ("MAC", &["X", "L", "H"]),
    ("MAT", &["X", "N", "P"]),
    ("MPR", &["X", "N", "L", "H"]),
    ("MUI", &["X", "N", "P", "A"]),
    ("MVC", &["X", "H", "L", "N"]),
    ("MVI", &["X", "H", "L", "N"]),
    ("MVA", &["X", "H", "L", "N"]),
    ("MSC", &["X", "H", "L", "N"]),
    ("MSI", &["X", "S", "H", "L", "N"]),
    ("MSA", &["X", "S", "H", "L", "N"]),
    ("S", &["X", "N", "P"]),
    ("AU", &["X", "N", "Y"]),
    ("R", &["X", "A", "U", "I"]),
    ("V", &["X", "D", "C"]),
    ("RE", &["X", "L", "M", "H"]),
    ("U", &["X", "Clear", "Green", "Amber", "Red"]),
];

fn metrics_for(version: &str) -> Option<&'static [(&'static str, &'static [&'static str])]> {
    match version {
        "2.0" => Some(CVSS20_METRICS),
        "3.0" | "3.1" => Some(CVSS3_METRICS),
        "4.0" => Some(CVSS40_METRICS),
        _ => None,
    }
}

fn required_for(version: &str) -> &'static [&'static str] {
    match version {
        "2.0" => &["AV", "AC", "Au", "C", "I", "A"],
        "4.0" => &[
            "AV", "AC", "AT", "PR", "UI", "VC", "VI", "VA", "SC", "SI", "SA",
        ],
        _ => &["AV", "AC", "PR", "UI", "S", "C", "I", "A"],
    }
}

fn split_version_prefix(raw: &str) -> Option<(String, &str)> {
    let head = raw.get(..5)?;
    if !head.eq_ignore_ascii_case("CVSS:") {
        return None;
    }
    let rest = &raw[5..];
    let mut i = 0;
    let bytes = rest.as_bytes();
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == 0 || i >= bytes.len() || bytes[i] != b'.' {
        return None;
    }
    let mut j = i + 1;
    while j < bytes.len() && bytes[j].is_ascii_digit() {
        j += 1;
    }
    if j == i + 1 || j >= bytes.len() || bytes[j] != b'/' {
        return None;
    }
    Some((rest[..j].to_string(), &rest[j + 1..]))
}

fn parse_cvss_vector(
    text: &str,
    version_flag: Option<&str>,
) -> Res<(String, BTreeMap<String, String>)> {
    let raw = text.trim();
    if raw.is_empty() {
        return zb_err("cvss: empty vector");
    }
    let (mut version, body) = match split_version_prefix(raw) {
        Some((v, b)) => (Some(v), b),
        None => (None, raw),
    };
    if let Some(flag_raw) = version_flag {
        let flag = flag_raw.trim();
        if metrics_for(flag).is_none() {
            return zb_err(format!(
                "cvss: unsupported --version {} (supported: 2.0, 3.0, 3.1, 4.0)",
                name_text_str(flag)
            ));
        }
        match &version {
            None => version = Some(flag.to_string()),
            Some(v) if v != flag => {
                return zb_err(format!(
                    "cvss: --version {} does not match vector version {}",
                    flag, v
                ));
            }
            _ => {}
        }
    }
    if version.is_none() {
        let has_au = body.split('/').any(|seg| {
            seg.split(':')
                .next()
                .unwrap_or("")
                .eq_ignore_ascii_case("Au")
        });
        if has_au {
            version = Some("2.0".to_string());
        } else {
            return zb_err(
                "cvss: missing CVSS version prefix (expected CVSS:2.0/, CVSS:3.0/, CVSS:3.1/ or CVSS:4.0/)",
            );
        }
    }
    let version = version.unwrap();
    let metrics = match metrics_for(&version) {
        Some(m) => m,
        None => {
            return zb_err(format!(
                "cvss: unsupported CVSS version {} (supported: 2.0, 3.0, 3.1, 4.0)",
                name_text_str(&version)
            ));
        }
    };
    let mut values: BTreeMap<String, String> = BTreeMap::new();
    for segment in body.split('/') {
        if segment.is_empty() {
            return zb_err("cvss: empty metric segment in vector");
        }
        if segment.matches(':').count() != 1 {
            return zb_err(format!(
                "cvss: malformed metric {} (expected NAME:value)",
                name_text_str(segment)
            ));
        }
        let (name, value) = segment.split_once(':').unwrap();
        let canonical_name = metrics
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(n, _)| *n);
        let canonical_name = match canonical_name {
            Some(n) => n,
            None => {
                return zb_err(format!(
                    "cvss: unknown metric {} for CVSS {}",
                    name_text_str(name),
                    version
                ));
            }
        };
        if values.contains_key(canonical_name) {
            return zb_err(format!("cvss: duplicate metric {}", canonical_name));
        }
        let allowed: &[&str] = metrics
            .iter()
            .find(|(n, _)| *n == canonical_name)
            .map(|(_, v)| *v)
            .unwrap();
        let canonical_value = allowed
            .iter()
            .find(|v| v.eq_ignore_ascii_case(value))
            .cloned();
        let canonical_value = match canonical_value {
            Some(v) => v,
            None => {
                return zb_err(format!(
                    "cvss: invalid value {} for metric {}",
                    name_text_str(value),
                    canonical_name
                ));
            }
        };
        values.insert(canonical_name.to_string(), canonical_value.to_string());
    }
    for name in required_for(&version) {
        if !values.contains_key(*name) {
            return zb_err(format!("cvss: missing required metric {}", name));
        }
    }
    Ok((version, values))
}

fn canonical_cvss_vector(version: &str, values: &BTreeMap<String, String>) -> String {
    let metrics = metrics_for(version).unwrap();
    let parts: Vec<String> = metrics
        .iter()
        .filter_map(|(n, _)| values.get(*n).map(|v| format!("{}:{}", n, v)))
        .collect();
    let body = parts.join("/");
    if version == "2.0" {
        body
    } else {
        format!("CVSS:{}/{}", version, body)
    }
}

fn severity_for(version: &str, tenths: i64) -> &'static str {
    if tenths == 0 {
        "none"
    } else if tenths < 40 {
        "low"
    } else if tenths < 70 {
        "medium"
    } else if version == "2.0" || tenths < 90 {
        "high"
    } else {
        "critical"
    }
}

fn get<'a>(m: &'a BTreeMap<String, String>, name: &str) -> &'a str {
    m.get(name).map(|s| s.as_str()).unwrap_or("")
}

fn get_or<'a>(m: &'a BTreeMap<String, String>, name: &str, default: &'a str) -> &'a str {
    m.get(name).map(|s| s.as_str()).unwrap_or(default)
}

// CVSS 2.0 (FIRST v2.0 guide, base/temporal/environmental equations)

fn round1(v: Dec) -> Dec {
    v.quantize(1)
}

fn cvss20_score(m: &BTreeMap<String, String>) -> Dec {
    let av = table_dec(
        &[("L", "0.395"), ("A", "0.646"), ("N", "1.0")],
        get(m, "AV"),
    );
    let ac = table_dec(&[("H", "0.35"), ("M", "0.61"), ("L", "0.71")], get(m, "AC"));
    let au = table_dec(
        &[("M", "0.45"), ("S", "0.56"), ("N", "0.704")],
        get(m, "Au"),
    );
    let cia = [("N", "0"), ("P", "0.275"), ("C", "0.66")];
    let c = table_dec(&cia, get(m, "C"));
    let i = table_dec(&cia, get(m, "I"));
    let a = table_dec(&cia, get(m, "A"));
    let exploitability = Dec::int(20) * av * ac * au;
    let base_score = |impact: Dec| -> Dec {
        let factor = if impact.is_zero() {
            Dec::zero()
        } else {
            Dec::parse("1.176")
        };
        let value = (Dec::parse("0.6") * impact + Dec::parse("0.4") * exploitability.clone()
            - Dec::parse("1.5"))
            * factor;
        round1(value)
    };
    let one = Dec::int(1);
    let impact = Dec::parse("10.41")
        * (one.clone()
            - (one.clone() - c.clone()) * (one.clone() - i.clone()) * (one.clone() - a.clone()));
    let base = dec_max(Dec::zero(), base_score(impact));
    let temporal_present = ["E", "RL", "RC"].iter().any(|n| get_or(m, n, "ND") != "ND");
    let environmental_present = ["CDP", "TD", "CR", "IR", "AR"]
        .iter()
        .any(|n| get_or(m, n, "ND") != "ND");
    let e = table_dec(
        &[
            ("U", "0.85"),
            ("POC", "0.9"),
            ("F", "0.95"),
            ("H", "1.0"),
            ("ND", "1.0"),
        ],
        get_or(m, "E", "ND"),
    );
    let rl = table_dec(
        &[
            ("OF", "0.87"),
            ("TF", "0.90"),
            ("W", "0.95"),
            ("U", "1.0"),
            ("ND", "1.0"),
        ],
        get_or(m, "RL", "ND"),
    );
    let rc = table_dec(
        &[("UC", "0.90"), ("UR", "0.95"), ("C", "1.0"), ("ND", "1.0")],
        get_or(m, "RC", "ND"),
    );
    let temporal = round1(base.clone() * e.clone() * rl.clone() * rc.clone());
    if !environmental_present {
        return if temporal_present { temporal } else { base };
    }
    let req: &[(&str, &str)] = &[("L", "0.5"), ("M", "1.0"), ("H", "1.51"), ("ND", "1.0")];
    let cr = table_dec(req, get_or(m, "CR", "ND"));
    let ir = table_dec(req, get_or(m, "IR", "ND"));
    let ar = table_dec(req, get_or(m, "AR", "ND"));
    let adjusted_impact = dec_min(
        Dec::int(10),
        Dec::parse("10.41")
            * (one.clone()
                - (one.clone() - c.clone() * cr)
                    * (one.clone() - i.clone() * ir)
                    * (one.clone() - a.clone() * ar)),
    );
    let adjusted_base = base_score(adjusted_impact);
    let adjusted_temporal = round1(adjusted_base * e * rl * rc);
    let cdp = table_dec(
        &[
            ("N", "0"),
            ("L", "0.1"),
            ("LM", "0.3"),
            ("MH", "0.4"),
            ("H", "0.5"),
            ("ND", "0"),
        ],
        get_or(m, "CDP", "ND"),
    );
    let td = table_dec(
        &[
            ("N", "0"),
            ("L", "0.25"),
            ("M", "0.75"),
            ("H", "1.00"),
            ("ND", "1.00"),
        ],
        get_or(m, "TD", "ND"),
    );
    let ten = Dec::int(10);
    let environmental =
        round1((adjusted_temporal.clone() + (ten.clone() - adjusted_temporal) * cdp) * td);
    dec_min(ten, dec_max(Dec::zero(), environmental))
}

// CVSS 3.0 / 3.1 (FIRST equations; 3.1 round-up per Appendix A, 3.0 round-up
// is the exact mathematical ceiling to one decimal place)

fn roundup3(value: Dec, version: &str) -> Dec {
    if version == "3.1" {
        let q5 = value.quantize(5);
        let low4_zero = (0..4).all(|k| q5.digits.get(k).cloned().unwrap_or(0) == 0);
        if low4_zero {
            return q5;
        }
        let shifted: Vec<u8> = if q5.digits.len() > 4 {
            q5.digits[4..].to_vec()
        } else {
            vec![0]
        };
        let plus = add_mag(&shifted, &[1]);
        return norm(plus, false, 1);
    }
    value.ceil_to(1)
}

fn cvss3_score(m: &BTreeMap<String, String>, version: &str) -> Dec {
    let av_table: &[(&str, &str)] = &[("N", "0.85"), ("A", "0.62"), ("L", "0.55"), ("P", "0.2")];
    let ac_table: &[(&str, &str)] = &[("L", "0.77"), ("H", "0.44")];
    let ui_table: &[(&str, &str)] = &[("N", "0.85"), ("R", "0.62")];
    let cia_table: &[(&str, &str)] = &[("N", "0"), ("L", "0.22"), ("H", "0.56")];
    let pr_table = |scope: &str| -> &[(&str, &str)] {
        if scope == "C" {
            &[("N", "0.85"), ("L", "0.68"), ("H", "0.5")]
        } else {
            &[("N", "0.85"), ("L", "0.62"), ("H", "0.27")]
        }
    };
    let modified = |base_name: &str| -> String {
        let mod_value = get_or(m, &format!("M{}", base_name), "X");
        if mod_value == "X" {
            get(m, base_name).to_string()
        } else {
            mod_value.to_string()
        }
    };
    let scope = get(m, "S").to_string();
    let modified_scope = modified("S");
    let c = table_dec(cia_table, get(m, "C"));
    let i = table_dec(cia_table, get(m, "I"));
    let a = table_dec(cia_table, get(m, "A"));
    let one = Dec::int(1);
    let iss = one.clone() - (one.clone() - c) * (one.clone() - i) * (one.clone() - a);
    let scope_coefficient = if scope == "U" {
        Dec::parse("6.42")
    } else {
        Dec::parse("7.52")
    };
    let impact = if scope == "U" {
        scope_coefficient * iss.clone()
    } else {
        scope_coefficient * (iss.clone() - Dec::parse("0.029"))
            - Dec::parse("3.25") * (iss - Dec::parse("0.02")).pow(15)
    };
    let exploitability = Dec::parse("8.22")
        * table_dec(av_table, get(m, "AV"))
        * table_dec(ac_table, get(m, "AC"))
        * table_dec(pr_table(&scope), get(m, "PR"))
        * table_dec(ui_table, get(m, "UI"));
    let ten = Dec::int(10);
    let base = if impact.cmp_dec(&Dec::zero()) != Ordering::Greater {
        Dec::zero()
    } else if scope == "U" {
        roundup3(
            dec_min(impact + exploitability.clone(), ten.clone()),
            version,
        )
    } else {
        roundup3(
            dec_min(Dec::parse("1.08") * (impact + exploitability), ten.clone()),
            version,
        )
    };
    let e = table_dec(
        &[
            ("X", "1"),
            ("H", "1"),
            ("F", "0.97"),
            ("P", "0.94"),
            ("U", "0.91"),
        ],
        get_or(m, "E", "X"),
    );
    let rl = table_dec(
        &[
            ("X", "1"),
            ("O", "0.95"),
            ("T", "0.96"),
            ("W", "0.97"),
            ("U", "1"),
        ],
        get_or(m, "RL", "X"),
    );
    let rc = table_dec(
        &[("X", "1"), ("U", "0.92"), ("R", "0.96"), ("C", "1")],
        get_or(m, "RC", "X"),
    );
    let temporal = roundup3(base.clone() * e.clone() * rl.clone() * rc.clone(), version);
    let temporal_present = ["E", "RL", "RC"].iter().any(|n| get_or(m, n, "X") != "X");
    let environmental_names = [
        "CR", "IR", "AR", "MAV", "MAC", "MPR", "MUI", "MS", "MC", "MI", "MA",
    ];
    let environmental_present = environmental_names.iter().any(|n| get_or(m, n, "X") != "X");
    if !environmental_present {
        return if temporal_present { temporal } else { base };
    }
    let req_table: &[(&str, &str)] = &[("X", "1"), ("L", "0.5"), ("M", "1"), ("H", "1.5")];
    let mc = table_dec(cia_table, &modified("C"));
    let mi = table_dec(cia_table, &modified("I"));
    let ma = table_dec(cia_table, &modified("A"));
    let miss = dec_min(
        one.clone()
            - (one.clone() - mc * table_dec(req_table, get_or(m, "CR", "X")))
                * (one.clone() - mi * table_dec(req_table, get_or(m, "IR", "X")))
                * (one.clone() - ma * table_dec(req_table, get_or(m, "AR", "X"))),
        Dec::parse("0.915"),
    );
    let mod_coefficient = if modified_scope == "U" {
        Dec::parse("6.42")
    } else {
        Dec::parse("7.52")
    };
    let modified_impact = if modified_scope == "U" {
        mod_coefficient * miss.clone()
    } else if version == "3.1" {
        mod_coefficient * (miss.clone() - Dec::parse("0.029"))
            - Dec::parse("3.25") * (miss * Dec::parse("0.9731") - Dec::parse("0.02")).pow(13)
    } else {
        mod_coefficient * (miss.clone() - Dec::parse("0.029"))
            - Dec::parse("3.25") * (miss - Dec::parse("0.02")).pow(15)
    };
    if modified_impact.cmp_dec(&Dec::zero()) != Ordering::Greater {
        return Dec::zero();
    }
    let modified_exploitability = Dec::parse("8.22")
        * table_dec(av_table, &modified("AV"))
        * table_dec(ac_table, &modified("AC"))
        * table_dec(pr_table(&modified_scope), &modified("PR"))
        * table_dec(ui_table, &modified("UI"));
    let inner = if modified_scope == "U" {
        roundup3(
            dec_min(modified_impact + modified_exploitability, ten.clone()),
            version,
        )
    } else {
        roundup3(
            dec_min(
                Dec::parse("1.08") * (modified_impact + modified_exploitability),
                ten,
            ),
            version,
        )
    };
    roundup3(inner * e * rl * rc, version)
}

// CVSS 4.0 (FIRST macro-vector tables and interpolation, exact rationals)

const CVSS40_LOOKUP: &[(&str, &str)] = &[
    ("000000", "10"),
    ("000001", "9.9"),
    ("000010", "9.8"),
    ("000011", "9.5"),
    ("000020", "9.5"),
    ("000021", "9.2"),
    ("000100", "10"),
    ("000101", "9.6"),
    ("000110", "9.3"),
    ("000111", "8.7"),
    ("000120", "9.1"),
    ("000121", "8.1"),
    ("000200", "9.3"),
    ("000201", "9"),
    ("000210", "8.9"),
    ("000211", "8"),
    ("000220", "8.1"),
    ("000221", "6.8"),
    ("001000", "9.8"),
    ("001001", "9.5"),
    ("001010", "9.5"),
    ("001011", "9.2"),
    ("001020", "9"),
    ("001021", "8.4"),
    ("001100", "9.3"),
    ("001101", "9.2"),
    ("001110", "8.9"),
    ("001111", "8.1"),
    ("001120", "8.1"),
    ("001121", "6.5"),
    ("001200", "8.8"),
    ("001201", "8"),
    ("001210", "7.8"),
    ("001211", "7"),
    ("001220", "6.9"),
    ("001221", "4.8"),
    ("002001", "9.2"),
    ("002011", "8.2"),
    ("002021", "7.2"),
    ("002101", "7.9"),
    ("002111", "6.9"),
    ("002121", "5"),
    ("002201", "6.9"),
    ("002211", "5.5"),
    ("002221", "2.7"),
    ("010000", "9.9"),
    ("010001", "9.7"),
    ("010010", "9.5"),
    ("010011", "9.2"),
    ("010020", "9.2"),
    ("010021", "8.5"),
    ("010100", "9.5"),
    ("010101", "9.1"),
    ("010110", "9"),
    ("010111", "8.3"),
    ("010120", "8.4"),
    ("010121", "7.1"),
    ("010200", "9.2"),
    ("010201", "8.1"),
    ("010210", "8.2"),
    ("010211", "7.1"),
    ("010220", "7.2"),
    ("010221", "5.3"),
    ("011000", "9.5"),
    ("011001", "9.3"),
    ("011010", "9.2"),
    ("011011", "8.5"),
    ("011020", "8.5"),
    ("011021", "7.3"),
    ("011100", "9.2"),
    ("011101", "8.2"),
    ("011110", "8"),
    ("011111", "7.2"),
    ("011120", "7"),
    ("011121", "5.9"),
    ("011200", "8.4"),
    ("011201", "7"),
    ("011210", "7.1"),
    ("011211", "5.2"),
    ("011220", "5"),
    ("011221", "3"),
    ("012001", "8.6"),
    ("012011", "7.5"),
    ("012021", "5.2"),
    ("012101", "7.1"),
    ("012111", "5.2"),
    ("012121", "2.9"),
    ("012201", "6.3"),
    ("012211", "2.9"),
    ("012221", "1.7"),
    ("100000", "9.8"),
    ("100001", "9.5"),
    ("100010", "9.4"),
    ("100011", "8.7"),
    ("100020", "9.1"),
    ("100021", "8.1"),
    ("100100", "9.4"),
    ("100101", "8.9"),
    ("100110", "8.6"),
    ("100111", "7.4"),
    ("100120", "7.7"),
    ("100121", "6.4"),
    ("100200", "8.7"),
    ("100201", "7.5"),
    ("100210", "7.4"),
    ("100211", "6.3"),
    ("100220", "6.3"),
    ("100221", "4.9"),
    ("101000", "9.4"),
    ("101001", "8.9"),
    ("101010", "8.8"),
    ("101011", "7.7"),
    ("101020", "7.6"),
    ("101021", "6.7"),
    ("101100", "8.6"),
    ("101101", "7.6"),
    ("101110", "7.4"),
    ("101111", "5.8"),
    ("101120", "5.9"),
    ("101121", "5"),
    ("101200", "7.2"),
    ("101201", "5.7"),
    ("101210", "5.7"),
    ("101211", "5.2"),
    ("101220", "5.2"),
    ("101221", "2.5"),
    ("102001", "8.3"),
    ("102011", "7"),
    ("102021", "5.4"),
    ("102101", "6.5"),
    ("102111", "5.8"),
    ("102121", "2.6"),
    ("102201", "5.3"),
    ("102211", "2.1"),
    ("102221", "1.3"),
    ("110000", "9.5"),
    ("110001", "9"),
    ("110010", "8.8"),
    ("110011", "7.6"),
    ("110020", "7.6"),
    ("110021", "7"),
    ("110100", "9"),
    ("110101", "7.7"),
    ("110110", "7.5"),
    ("110111", "6.2"),
    ("110120", "6.1"),
    ("110121", "5.3"),
    ("110200", "7.7"),
    ("110201", "6.6"),
    ("110210", "6.8"),
    ("110211", "5.9"),
    ("110220", "5.2"),
    ("110221", "3"),
    ("111000", "8.9"),
    ("111001", "7.8"),
    ("111010", "7.6"),
    ("111011", "6.7"),
    ("111020", "6.2"),
    ("111021", "5.8"),
    ("111100", "7.4"),
    ("111101", "5.9"),
    ("111110", "5.7"),
    ("111111", "5.7"),
    ("111120", "4.7"),
    ("111121", "2.3"),
    ("111200", "6.1"),
    ("111201", "5.2"),
    ("111210", "5.7"),
    ("111211", "2.9"),
    ("111220", "2.4"),
    ("111221", "1.6"),
    ("112001", "7.1"),
    ("112011", "5.9"),
    ("112021", "3"),
    ("112101", "5.8"),
    ("112111", "2.6"),
    ("112121", "1.5"),
    ("112201", "2.3"),
    ("112211", "1.3"),
    ("112221", "0.6"),
    ("200000", "9.3"),
    ("200001", "8.7"),
    ("200010", "8.6"),
    ("200011", "7.2"),
    ("200020", "7.5"),
    ("200021", "5.8"),
    ("200100", "8.6"),
    ("200101", "7.4"),
    ("200110", "7.4"),
    ("200111", "6.1"),
    ("200120", "5.6"),
    ("200121", "3.4"),
    ("200200", "7"),
    ("200201", "5.4"),
    ("200210", "5.2"),
    ("200211", "4"),
    ("200220", "4"),
    ("200221", "2.2"),
    ("201000", "8.5"),
    ("201001", "7.5"),
    ("201010", "7.4"),
    ("201011", "5.5"),
    ("201020", "6.2"),
    ("201021", "5.1"),
    ("201100", "7.2"),
    ("201101", "5.7"),
    ("201110", "5.5"),
    ("201111", "4.1"),
    ("201120", "4.6"),
    ("201121", "1.9"),
    ("201200", "5.3"),
    ("201201", "3.6"),
    ("201210", "3.4"),
    ("201211", "1.9"),
    ("201220", "1.9"),
    ("201221", "0.8"),
    ("202001", "6.4"),
    ("202011", "5.1"),
    ("202021", "2"),
    ("202101", "4.7"),
    ("202111", "2.1"),
    ("202121", "1.1"),
    ("202201", "2.4"),
    ("202211", "0.9"),
    ("202221", "0.4"),
    ("210000", "8.8"),
    ("210001", "7.5"),
    ("210010", "7.3"),
    ("210011", "5.3"),
    ("210020", "6"),
    ("210021", "5"),
    ("210100", "7.3"),
    ("210101", "5.5"),
    ("210110", "5.9"),
    ("210111", "4"),
    ("210120", "4.1"),
    ("210121", "2"),
    ("210200", "5.4"),
    ("210201", "4.3"),
    ("210210", "4.5"),
    ("210211", "2.2"),
    ("210220", "2"),
    ("210221", "1.1"),
    ("211000", "7.5"),
    ("211001", "5.5"),
    ("211010", "5.8"),
    ("211011", "4.5"),
    ("211020", "4"),
    ("211021", "2.1"),
    ("211100", "6.1"),
    ("211101", "5.1"),
    ("211110", "4.8"),
    ("211111", "1.8"),
    ("211120", "2"),
    ("211121", "0.9"),
    ("211200", "4.6"),
    ("211201", "1.8"),
    ("211210", "1.7"),
    ("211211", "0.7"),
    ("211220", "0.8"),
    ("211221", "0.2"),
    ("212001", "5.3"),
    ("212011", "2.4"),
    ("212021", "1.4"),
    ("212101", "2.4"),
    ("212111", "1.2"),
    ("212121", "0.5"),
    ("212201", "1"),
    ("212211", "0.3"),
    ("212221", "0.1"),
];

fn cvss40_level(name: &str, value: &str) -> i32 {
    let table: &[(&str, i32)] = match name {
        "AV" => &[("N", 0), ("A", 1), ("L", 2), ("P", 3)],
        "PR" => &[("N", 0), ("L", 1), ("H", 2)],
        "UI" => &[("N", 0), ("P", 1), ("A", 2)],
        "AC" => &[("L", 0), ("H", 1)],
        "AT" => &[("N", 0), ("P", 1)],
        "SI" | "SA" => &[("S", 0), ("H", 1), ("L", 2), ("N", 3)],
        "CR" | "IR" | "AR" => &[("H", 0), ("M", 1), ("L", 2)],
        _ => &[("H", 0), ("L", 1), ("N", 2)],
    };
    table
        .iter()
        .find(|(k, _)| *k == value)
        .map(|(_, v)| *v)
        .expect("validated metric value")
}

fn cvss40_depth(group: &str, eqs: &[i32; 6]) -> i32 {
    match group {
        "eq1" => [1, 4, 5][eqs[0] as usize],
        "eq2" => [1, 2][eqs[1] as usize],
        "eq4" => [6, 5, 4][eqs[3] as usize],
        _ => match (eqs[2], eqs[5]) {
            (0, 0) => 7,
            (0, 1) => 6,
            (1, 0) | (1, 1) => 8,
            _ => 10,
        },
    }
}

type MaxVec = &'static [(&'static str, &'static str)];

fn cvss40_maxes(group: &str, eqs: &[i32; 6]) -> &'static [MaxVec] {
    match group {
        "eq1" => match eqs[0] {
            0 => &[&[("AV", "N"), ("PR", "N"), ("UI", "N")]],
            1 => &[
                &[("AV", "A"), ("PR", "N"), ("UI", "N")],
                &[("AV", "N"), ("PR", "L"), ("UI", "N")],
                &[("AV", "N"), ("PR", "N"), ("UI", "P")],
            ],
            _ => &[
                &[("AV", "P"), ("PR", "N"), ("UI", "N")],
                &[("AV", "A"), ("PR", "L"), ("UI", "P")],
            ],
        },
        "eq2" => match eqs[1] {
            0 => &[&[("AC", "L"), ("AT", "N")]],
            _ => &[&[("AC", "H"), ("AT", "N")], &[("AC", "L"), ("AT", "P")]],
        },
        "eq4" => match eqs[3] {
            0 => &[&[("SC", "H"), ("SI", "S"), ("SA", "S")]],
            1 => &[&[("SC", "H"), ("SI", "H"), ("SA", "H")]],
            _ => &[&[("SC", "L"), ("SI", "L"), ("SA", "L")]],
        },
        _ => match (eqs[2], eqs[5]) {
            (0, 0) => &[&[
                ("VC", "H"),
                ("VI", "H"),
                ("VA", "H"),
                ("CR", "H"),
                ("IR", "H"),
                ("AR", "H"),
            ]],
            (0, 1) => &[
                &[
                    ("VC", "H"),
                    ("VI", "H"),
                    ("VA", "L"),
                    ("CR", "M"),
                    ("IR", "M"),
                    ("AR", "H"),
                ],
                &[
                    ("VC", "H"),
                    ("VI", "H"),
                    ("VA", "H"),
                    ("CR", "M"),
                    ("IR", "M"),
                    ("AR", "M"),
                ],
            ],
            (1, 0) => &[
                &[
                    ("VC", "L"),
                    ("VI", "H"),
                    ("VA", "H"),
                    ("CR", "H"),
                    ("IR", "H"),
                    ("AR", "H"),
                ],
                &[
                    ("VC", "H"),
                    ("VI", "L"),
                    ("VA", "H"),
                    ("CR", "H"),
                    ("IR", "H"),
                    ("AR", "H"),
                ],
            ],
            (1, 1) => &[
                &[
                    ("VC", "L"),
                    ("VI", "H"),
                    ("VA", "L"),
                    ("CR", "H"),
                    ("IR", "M"),
                    ("AR", "H"),
                ],
                &[
                    ("VC", "L"),
                    ("VI", "H"),
                    ("VA", "H"),
                    ("CR", "H"),
                    ("IR", "M"),
                    ("AR", "M"),
                ],
                &[
                    ("VC", "H"),
                    ("VI", "L"),
                    ("VA", "H"),
                    ("CR", "M"),
                    ("IR", "H"),
                    ("AR", "M"),
                ],
                &[
                    ("VC", "H"),
                    ("VI", "L"),
                    ("VA", "L"),
                    ("CR", "M"),
                    ("IR", "H"),
                    ("AR", "H"),
                ],
                &[
                    ("VC", "L"),
                    ("VI", "L"),
                    ("VA", "H"),
                    ("CR", "H"),
                    ("IR", "H"),
                    ("AR", "M"),
                ],
            ],
            _ => &[&[
                ("VC", "L"),
                ("VI", "L"),
                ("VA", "L"),
                ("CR", "H"),
                ("IR", "H"),
                ("AR", "H"),
            ]],
        },
    }
}

fn cvss40_score(m: &BTreeMap<String, String>) -> Res<Dec> {
    fn effective(m: &BTreeMap<String, String>, name: &str) -> String {
        if name == "E" {
            let v = get_or(m, "E", "X");
            return if v == "X" {
                "A".to_string()
            } else {
                v.to_string()
            };
        }
        if ["CR", "IR", "AR"].contains(&name) {
            let v = get_or(m, name, "X");
            return if v == "X" {
                "H".to_string()
            } else {
                v.to_string()
            };
        }
        let mod_value = get_or(m, &format!("M{}", name), "X");
        if mod_value != "X" {
            return mod_value.to_string();
        }
        get(m, name).to_string()
    }
    if ["VC", "VI", "VA", "SC", "SI", "SA"]
        .iter()
        .all(|n| effective(m, n) == "N")
    {
        return Ok(Dec::zero());
    }
    let av = effective(m, "AV");
    let pr = effective(m, "PR");
    let ui = effective(m, "UI");
    let eq1 = if av == "N" && pr == "N" && ui == "N" {
        0
    } else if (av == "N" || pr == "N" || ui == "N") && av != "P" {
        1
    } else {
        2
    };
    let eq2 = if effective(m, "AC") == "L" && effective(m, "AT") == "N" {
        0
    } else {
        1
    };
    let eq3 = if effective(m, "VC") == "H" && effective(m, "VI") == "H" {
        0
    } else if ["VC", "VI", "VA"].iter().any(|n| effective(m, n) == "H") {
        1
    } else {
        2
    };
    let eq4 = if get_or(m, "MSI", "X") == "S" || get_or(m, "MSA", "X") == "S" {
        0
    } else if ["SC", "SI", "SA"].iter().any(|n| effective(m, n) == "H") {
        1
    } else {
        2
    };
    let eq5 = match effective(m, "E").as_str() {
        "A" => 0,
        "P" => 1,
        _ => 2,
    };
    let eq6 = if (effective(m, "CR") == "H" && effective(m, "VC") == "H")
        || (effective(m, "IR") == "H" && effective(m, "VI") == "H")
        || (effective(m, "AR") == "H" && effective(m, "VA") == "H")
    {
        0
    } else {
        1
    };
    let eqs: [i32; 6] = [eq1, eq2, eq3, eq4, eq5, eq6];
    let lookup = |e: [i32; 6]| -> Option<Rat> {
        let key: String = e.iter().map(|v| v.to_string()).collect();
        CVSS40_LOOKUP
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| Rat::from_tenths_str(v))
    };
    let macro_key: String = eqs.iter().map(|v| v.to_string()).collect();
    let value = match lookup(eqs) {
        Some(v) => v,
        None => {
            return zb_err(format!(
                "cvss: no macrovector score for CVSS 4.0 macro {}",
                macro_key
            ));
        }
    };
    let lower = |delta: [i32; 6]| -> Option<Rat> {
        let mut e = eqs;
        for i in 0..6 {
            e[i] += delta[i];
        }
        lookup(e)
    };
    let mut lowers: Vec<(&str, Option<Rat>)> = vec![
        ("eq1", lower([1, 0, 0, 0, 0, 0])),
        ("eq2", lower([0, 1, 0, 0, 0, 0])),
        ("eq4", lower([0, 0, 0, 1, 0, 0])),
        ("eq5", lower([0, 0, 0, 0, 1, 0])),
    ];
    let eq3eq6_lower = match (eq3, eq6) {
        (0, 0) => {
            let left = lower([0, 0, 0, 0, 0, 1]);
            let right = lower([0, 0, 1, 0, 0, 0]);
            match (left, right) {
                (Some(a), Some(b)) => Some(if a.cmp_rat(b) == Ordering::Greater {
                    a
                } else {
                    b
                }),
                (Some(a), None) => Some(a),
                (None, b) => b,
            }
        }
        (0, 1) | (1, 1) => lower([0, 0, 1, 0, 0, 0]),
        (1, 0) => lower([0, 0, 0, 0, 0, 1]),
        _ => lower([0, 0, 1, 0, 0, 1]),
    };
    lowers.push(("eq3eq6", eq3eq6_lower));
    let groups: [(&str, &[&str]); 5] = [
        ("eq1", &["AV", "PR", "UI"]),
        ("eq2", &["AC", "AT"]),
        ("eq3eq6", &["VC", "VI", "VA", "CR", "IR", "AR"]),
        ("eq4", &["SC", "SI", "SA"]),
        ("eq5", &[]),
    ];
    let level_names = [
        "AV", "PR", "UI", "AC", "AT", "VC", "VI", "VA", "SC", "SI", "SA", "CR", "IR", "AR",
    ];
    let mut distances: Option<BTreeMap<&str, i32>> = None;
    'outer: for part1 in cvss40_maxes("eq1", &eqs) {
        for part2 in cvss40_maxes("eq2", &eqs) {
            for part3 in cvss40_maxes("eq3eq6", &eqs) {
                for part4 in cvss40_maxes("eq4", &eqs) {
                    let mut maximum: BTreeMap<&str, &str> = BTreeMap::new();
                    for part in [part1, part2, part3, part4] {
                        for (k, v) in part.iter() {
                            maximum.insert(k, v);
                        }
                    }
                    let mut per_metric: BTreeMap<&str, i32> = BTreeMap::new();
                    let mut ok = true;
                    for name in level_names {
                        let d = cvss40_level(name, &effective(m, name))
                            - cvss40_level(name, maximum[name]);
                        if d < 0 {
                            ok = false;
                            break;
                        }
                        per_metric.insert(name, d);
                    }
                    if !ok {
                        continue;
                    }
                    let mut dist: BTreeMap<&str, i32> = BTreeMap::new();
                    for (group, names) in groups {
                        dist.insert(group, names.iter().map(|n| per_metric[n]).sum());
                    }
                    distances = Some(dist);
                    break 'outer;
                }
            }
        }
    }
    let distances = match distances {
        Some(d) => d,
        None => {
            return zb_err("cvss: no macrovector maximum found for CVSS 4.0 vector");
        }
    };
    let mut terms: Vec<Rat> = Vec::new();
    for (group, lower_score) in &lowers {
        let lower_score = match lower_score {
            Some(s) => *s,
            None => continue,
        };
        if *group == "eq5" {
            terms.push(Rat::new(0, 1));
        } else {
            let diff = value.sub(lower_score);
            let frac = Rat::new(distances[*group] as i128, cvss40_depth(group, &eqs) as i128);
            terms.push(diff.mul_rat(frac));
        }
    }
    let mut mean = Rat::new(0, 1);
    if !terms.is_empty() {
        let n_terms = terms.len() as i128;
        let mut sum = Rat::new(0, 1);
        for t in terms {
            sum = sum.add(t);
        }
        mean = sum.div_int(n_terms);
    }
    let mut score = value.sub(mean);
    if score.cmp_rat(Rat::new(0, 1)) == Ordering::Less {
        score = Rat::new(0, 1);
    }
    if score.cmp_rat(Rat::new(10, 1)) == Ordering::Greater {
        score = Rat::new(10, 1);
    }
    // Round half up to one decimal place, exactly:
    // tenths = floor(score * 10 + 1/2) = floor((20*num + den) / (2*den)).
    let tenths = ((score.num * 20 + score.den) / (2 * score.den)) as i64;
    Ok(Dec::int(tenths) * Dec::parse("0.1"))
}

pub fn canonical_for_version(vector: &str, version: &str) -> Res<String> {
    let (parsed_version, values) = parse_cvss_vector(vector, Some(version))?;
    if parsed_version != version {
        return zb_err(format!(
            "cvss: --version {} does not match vector version {}",
            version, parsed_version
        ));
    }
    Ok(canonical_cvss_vector(&version, &values))
}

pub fn score_cvss_vector(text: &str, version_flag: Option<&str>) -> Res<Value> {
    let (version, values) = parse_cvss_vector(text, version_flag)?;
    let score_tenths: i64 = if version == "2.0" {
        cvss20_score(&values).to_tenths()
    } else if version == "4.0" {
        cvss40_score(&values)?.to_tenths()
    } else {
        cvss3_score(&values, &version).to_tenths()
    };
    let mut obj = Map::new();
    obj.insert("version".to_string(), Value::String(version.clone()));
    obj.insert(
        "vector".to_string(),
        Value::String(canonical_cvss_vector(&version, &values)),
    );
    let score_text = format!("{}.{}", score_tenths / 10, score_tenths.abs() % 10);
    obj.insert(
        "score".to_string(),
        Value::Number(serde_json::from_str(&score_text).unwrap()),
    );
    obj.insert(
        "severity".to_string(),
        Value::String(severity_for(&version, score_tenths).to_string()),
    );
    Ok(Value::Object(obj))
}

/// Canonical metric name for a case-insensitive input, if the version knows it.
pub fn canonical_metric(version: &str, name: &str) -> Option<&'static str> {
    metrics_for(version)?
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(n, _)| *n)
}

/// Allowed values for a metric, in canonical order.
pub fn metric_values(version: &str, metric: &str) -> Option<&'static [&'static str]> {
    metrics_for(version)?
        .iter()
        .find(|(n, _)| *n == metric)
        .map(|(_, values)| *values)
}

/// Canonical value for a case-insensitive input, if the metric allows it.
pub fn canonical_metric_value(version: &str, metric: &str, value: &str) -> Option<&'static str> {
    metric_values(version, metric)?
        .iter()
        .find(|v| v.eq_ignore_ascii_case(value))
        .cloned()
}

/// Parse a vector into its version and canonical metric values. The version
/// prefix in the vector, when present, must match `version`.
pub fn parse_vector(text: &str, version: Option<&str>) -> Res<(String, BTreeMap<String, String>)> {
    parse_cvss_vector(text, version)
}

/// Rebuild the canonical vector string from parsed metric values.
pub fn canonical_vector(version: &str, values: &BTreeMap<String, String>) -> String {
    canonical_cvss_vector(version, values)
}

pub fn cmd_cvss(vector: String, version: Option<String>) -> Res<i32> {
    let payload = score_cvss_vector(&vector, version.as_deref())?;
    print_json(&payload);
    Ok(0)
}
