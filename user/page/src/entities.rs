//! Characters that HTML writes by name or number: `&amp;`, `&#351;`.
use alloc::string::String;

use crate::text::western;

/// By name, in order. Of HTML's names these are the ones pages use; the last
/// word tells the old ones, which are understood without a `;`.
const NAMES: [(&str, char, bool); 361] = [
    ("AElig", 'Æ', true), ("AMP", '&', true), ("Aacute", 'Á', true), ("Acirc", 'Â', true), ("Agrave", 'À', true), ("Alpha", 'Α', false),
    ("Aogon", 'Ą', false), ("Aring", 'Å', true), ("Atilde", 'Ã', true), ("Auml", 'Ä', true), ("Beta", 'Β', false), ("COPY", '©', true),
    ("Cacute", 'Ć', false), ("Ccaron", 'Č', false), ("Ccedil", 'Ç', true), ("Chi", 'Χ', false), ("Dagger", '‡', false), ("Delta", 'Δ', false),
    ("ETH", 'Ð', true), ("Eacute", 'É', true), ("Ecaron", 'Ě', false), ("Ecirc", 'Ê', true), ("Egrave", 'È', true), ("Eogon", 'Ę', false),
    ("Epsilon", 'Ε', false), ("Eta", 'Η', false), ("Euml", 'Ë', true), ("GT", '>', true), ("Gamma", 'Γ', false), ("Gbreve", 'Ğ', false),
    ("Iacute", 'Í', true), ("Icirc", 'Î', true), ("Idot", 'İ', false), ("Igrave", 'Ì', true), ("Iota", 'Ι', false), ("Iuml", 'Ï', true),
    ("Kappa", 'Κ', false), ("LT", '<', true), ("Lambda", 'Λ', false), ("Lstrok", 'Ł', false), ("Mu", 'Μ', false), ("Nacute", 'Ń', false),
    ("NewLine", '\u{a}', false), ("NoBreak", '\u{2060}', false), ("Ntilde", 'Ñ', true), ("Nu", 'Ν', false), ("OElig", 'Œ', false),
    ("Oacute", 'Ó', true), ("Ocirc", 'Ô', true), ("Ograve", 'Ò', true), ("Omega", 'Ω', false), ("Omicron", 'Ο', false), ("Oslash", 'Ø', true),
    ("Otilde", 'Õ', true), ("Ouml", 'Ö', true), ("Phi", 'Φ', false), ("Pi", 'Π', false), ("Prime", '″', false), ("Psi", 'Ψ', false),
    ("QUOT", '"', true), ("REG", '®', true), ("Rcaron", 'Ř', false), ("Rho", 'Ρ', false), ("Sacute", 'Ś', false), ("Scaron", 'Š', false),
    ("Scedil", 'Ş', false), ("Sigma", 'Σ', false), ("THORN", 'Þ', true), ("Tab", '\u{9}', false), ("Tau", 'Τ', false), ("Theta", 'Θ', false),
    ("Uacute", 'Ú', true), ("Ucirc", 'Û', true), ("Ugrave", 'Ù', true), ("Upsilon", 'Υ', false), ("Uuml", 'Ü', true), ("Xi", 'Ξ', false),
    ("Yacute", 'Ý', true), ("Yuml", 'Ÿ', false), ("Zacute", 'Ź', false), ("Zcaron", 'Ž', false), ("Zdot", 'Ż', false),
    ("ZeroWidthSpace", '\u{200b}', false), ("Zeta", 'Ζ', false), ("aacute", 'á', true), ("acirc", 'â', true), ("acute", '´', true),
    ("aelig", 'æ', true), ("agrave", 'à', true), ("alefsym", 'ℵ', false), ("alpha", 'α', false), ("amp", '&', true), ("and", '∧', false),
    ("ang", '∠', false), ("aogon", 'ą', false), ("apos", '\'', false), ("approx", '≈', false), ("aring", 'å', true), ("ast", '*', false),
    ("asymp", '≈', false), ("atilde", 'ã', true), ("auml", 'ä', true), ("bdquo", '„', false), ("beta", 'β', false), ("bigstar", '★', false),
    ("blacktriangleright", '▸', false), ("brvbar", '¦', true), ("bsol", '\\', false), ("bull", '•', false), ("bullet", '•', false),
    ("cacute", 'ć', false), ("cap", '∩', false), ("ccaron", 'č', false), ("ccedil", 'ç', true), ("cedil", '¸', true), ("cent", '¢', true),
    ("centerdot", '·', false), ("check", '✓', false), ("chi", 'χ', false), ("circ", 'ˆ', false), ("clubs", '♣', false), ("colon", ':', false),
    ("comma", ',', false), ("commat", '@', false), ("cong", '≅', false), ("copy", '©', true), ("crarr", '↵', false), ("cross", '✗', false),
    ("cup", '∪', false), ("curren", '¤', true), ("dArr", '⇓', false), ("dagger", '†', false), ("darr", '↓', false), ("dash", '‐', false),
    ("deg", '°', true), ("delta", 'δ', false), ("diams", '♦', false), ("divide", '÷', true), ("dollar", '$', false), ("dtrif", '▾', false),
    ("eacute", 'é', true), ("ecaron", 'ě', false), ("ecirc", 'ê', true), ("egrave", 'è', true), ("empty", '∅', false), ("emsp", '\u{2003}', false),
    ("ensp", '\u{2002}', false), ("eogon", 'ę', false), ("epsilon", 'ε', false), ("equals", '=', false), ("equiv", '≡', false), ("eta", 'η', false),
    ("eth", 'ð', true), ("euml", 'ë', true), ("euro", '€', false), ("excl", '!', false), ("exist", '∃', false), ("female", '♀', false),
    ("fnof", 'ƒ', false), ("forall", '∀', false), ("frac12", '½', true), ("frac13", '⅓', false), ("frac14", '¼', true), ("frac18", '⅛', false),
    ("frac23", '⅔', false), ("frac34", '¾', true), ("frac38", '⅜', false), ("frac58", '⅝', false), ("frac78", '⅞', false), ("frasl", '⁄', false),
    ("gamma", 'γ', false), ("gbreve", 'ğ', false), ("ge", '≥', false), ("geq", '≥', false), ("grave", '`', false), ("gt", '>', true),
    ("hArr", '⇔', false), ("hairsp", '\u{200a}', false), ("half", '½', false), ("harr", '↔', false), ("hearts", '♥', false), ("hellip", '…', false),
    ("hookrightarrow", '↪', false), ("horbar", '―', false), ("hyphen", '‐', false), ("iacute", 'í', true), ("icirc", 'î', true), ("iexcl", '¡', true),
    ("igrave", 'ì', true), ("image", 'ℑ', false), ("imath", 'ı', false), ("infin", '∞', false), ("inodot", 'ı', false), ("int", '∫', false),
    ("iota", 'ι', false), ("iquest", '¿', true), ("isin", '∈', false), ("iuml", 'ï', true), ("kappa", 'κ', false), ("lArr", '⇐', false),
    ("lambda", 'λ', false), ("lang", '〈', false), ("laquo", '«', true), ("larr", '←', false), ("lbrace", '{', false), ("lbrack", '[', false),
    ("lceil", '⌈', false), ("lcub", '{', false), ("ldquo", '“', false), ("le", '≤', false), ("leq", '≤', false), ("lfloor", '⌊', false),
    ("lowast", '∗', false), ("lowbar", '_', false), ("loz", '◊', false), ("lpar", '(', false), ("lrm", '\u{200e}', false), ("lsaquo", '‹', false),
    ("lsqb", '[', false), ("lsquo", '‘', false), ("lstrok", 'ł', false), ("lt", '<', true), ("ltrif", '◂', false), ("macr", '¯', true),
    ("male", '♂', false), ("mdash", '—', false), ("micro", 'µ', true), ("middot", '·', true), ("minus", '−', false), ("mu", 'μ', false),
    ("nabla", '∇', false), ("nacute", 'ń', false), ("nbsp", '\u{a0}', true), ("ncaron", 'ň', false), ("ndash", '–', false), ("ne", '≠', false),
    ("nearr", '↗', false), ("ni", '∋', false), ("not", '¬', true), ("notin", '∉', false), ("nsub", '⊄', false), ("ntilde", 'ñ', true),
    ("nu", 'ν', false), ("num", '#', false), ("numero", '№', false), ("numsp", '\u{2007}', false), ("oacute", 'ó', true), ("ocirc", 'ô', true),
    ("oelig", 'œ', false), ("ograve", 'ò', true), ("oline", '‾', false), ("omega", 'ω', false), ("omicron", 'ο', false), ("oplus", '⊕', false),
    ("or", '∨', false), ("ordf", 'ª', true), ("ordm", 'º', true), ("oslash", 'ø', true), ("otilde", 'õ', true), ("otimes", '⊗', false),
    ("ouml", 'ö', true), ("para", '¶', true), ("part", '∂', false), ("percnt", '%', false), ("period", '.', false), ("permil", '‰', false),
    ("perp", '⊥', false), ("phi", 'φ', false), ("phone", '☎', false), ("pi", 'π', false), ("piv", 'ϖ', false), ("plus", '+', false),
    ("plusmn", '±', true), ("pound", '£', true), ("prime", '′', false), ("prod", '∏', false), ("prop", '∝', false), ("psi", 'ψ', false),
    ("puncsp", '\u{2008}', false), ("quest", '?', false), ("quot", '"', true), ("rArr", '⇒', false), ("radic", '√', false), ("rang", '〉', false),
    ("raquo", '»', true), ("rarr", '→', false), ("rarrw", '↝', false), ("rbrace", '}', false), ("rbrack", ']', false), ("rcaron", 'ř', false),
    ("rceil", '⌉', false), ("rcub", '}', false), ("rdquo", '”', false), ("real", 'ℜ', false), ("reg", '®', true), ("rfloor", '⌋', false),
    ("rho", 'ρ', false), ("rlm", '\u{200f}', false), ("rpar", ')', false), ("rsaquo", '›', false), ("rsqb", ']', false), ("rsquo", '’', false),
    ("rtrif", '▸', false), ("sacute", 'ś', false), ("sbquo", '‚', false), ("scaron", 'š', false), ("scedil", 'ş', false), ("sdot", '⋅', false),
    ("searr", '↘', false), ("sect", '§', true), ("semi", ';', false), ("shy", '\u{ad}', true), ("sigma", 'σ', false), ("sigmaf", 'ς', false),
    ("sim", '∼', false), ("sol", '/', false), ("spades", '♠', false), ("star", '☆', false), ("starf", '★', false), ("sub", '⊂', false),
    ("sube", '⊆', false), ("sum", '∑', false), ("sup", '⊃', false), ("sup1", '¹', true), ("sup2", '²', true), ("sup3", '³', true),
    ("supe", '⊇', false), ("szlig", 'ß', true), ("tau", 'τ', false), ("there4", '∴', false), ("theta", 'θ', false), ("thetasym", 'ϑ', false),
    ("thinsp", '\u{2009}', false), ("thorn", 'þ', true), ("tilde", '˜', false), ("times", '×', true), ("trade", '™', false),
    ("triangleright", '▹', false), ("uArr", '⇑', false), ("uacute", 'ú', true), ("uarr", '↑', false), ("ucirc", 'û', true), ("ugrave", 'ù', true),
    ("uml", '¨', true), ("upsih", 'ϒ', false), ("upsilon", 'υ', false), ("utrif", '▴', false), ("uuml", 'ü', true), ("verbar", '|', false),
    ("vert", '|', false), ("weierp", '℘', false), ("xi", 'ξ', false), ("yacute", 'ý', true), ("yen", '¥', true), ("yuml", 'ÿ', true),
    ("zacute", 'ź', false), ("zcaron", 'ž', false), ("zdot", 'ż', false), ("zeta", 'ζ', false), ("zwj", '\u{200d}', false),
    ("zwnj", '\u{200c}', false),
];

/// The longest name above.
const LONGEST: usize = 24;

/// The character a number stands for; pages mean Windows' by the ones that
/// are none.
fn numbered(code: u32) -> char {
    match code {
        0x80..=0x9f => western(code as u8),
        0 => '\u{fffd}',
        _ => char::from_u32(code).unwrap_or('\u{fffd}'),
    }
}

/// What starts with the `&` of `text`: its character and how many bytes it
/// is, or `None` if that is just a `&`. In an attribute `&copy=1` is one.
fn one(text: &str, attribute: bool) -> Option<(char, usize)> {
    let rest = &text.as_bytes()[1..];
    if rest.first() == Some(&b'#') {
        let hex = matches!(rest.get(1), Some(b'x' | b'X'));
        let from = if hex { 2 } else { 1 };
        let radix = if hex { 16 } else { 10 };
        let digits = rest[from..].iter().take_while(|b| (**b as char).is_digit(radix)).count();
        let code = rest[from..from + digits].iter().fold(0u32, |code, b| {
            code.saturating_mul(radix).saturating_add((*b as char).to_digit(radix).unwrap_or(0))
        });
        let end = from + digits;
        return (digits > 0).then(|| (numbered(code), 1 + end + usize::from(rest.get(end) == Some(&b';'))));
    }
    let letters = rest.iter().take(LONGEST).take_while(|b| b.is_ascii_alphanumeric()).count();
    let ends = rest.get(letters) == Some(&b';');
    let known = |len: usize| NAMES.binary_search_by(|(name, ..)| name.as_bytes().cmp(&rest[..len])).ok().map(|n| NAMES[n]);
    if ends && let Some((_, ch, _)) = known(letters) {
        return Some((ch, letters + 2));
    }
    if attribute && (letters == 0 || rest.get(letters) == Some(&b'=') || rest.get(letters).is_some_and(u8::is_ascii_alphanumeric)) {
        return None;
    }
    // Of the old ones, the longest: `&notit` is `¬it`.
    let shortest = if attribute { letters } else { 2 };
    (shortest..=letters).rev().find_map(|len| known(len).filter(|known| known.2).map(|(_, ch, _)| (ch, len + 1)))
}

/// `text` with its characters in place of their names.
pub fn decode(text: &str, attribute: bool, into: &mut String) {
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        into.push_str(&rest[..at]);
        rest = &rest[at..];
        let (ch, len) = one(rest, attribute).unwrap_or(('&', 1));
        into.push(ch);
        rest = &rest[len..];
    }
    into.push_str(rest);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(text: &str, attribute: bool) -> String {
        let mut out = String::new();
        decode(text, attribute, &mut out);
        out
    }

    #[test]
    fn names_are_in_order_and_short() {
        assert!(NAMES.is_sorted_by(|a, b| a.0 < b.0) && NAMES.iter().all(|(name, ..)| name.len() <= LONGEST));
    }

    #[test]
    fn characters_by_name_and_number() {
        assert_eq!(plain("a &amp; b &lt;p&gt; &#351;&#x15F;&#X15f &hellip; &scedil;", false), "a & b <p> şşş … ş");
        assert_eq!(plain("&copy 1 &notit; &unknown; & && &; &#; &#x; &ampere", false), "© 1 ¬it; &unknown; & && &; &#; &#x; &ere");
        assert_eq!(plain("&#147;x&#0;&#xD800;&#99999999999;", false), "“x\u{fffd}\u{fffd}\u{fffd}");
        // Addresses are not taken apart.
        assert_eq!(plain("?a=1&copy=2&lt=3&amp;b&reg", true), "?a=1&copy=2&lt=3&b®");
        assert_eq!(plain("ş&", false), "ş&");
        assert_eq!(plain("&ş", false), "&ş");
    }
}
