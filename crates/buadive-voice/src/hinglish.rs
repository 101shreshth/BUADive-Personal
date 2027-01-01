//! Local Roman Hindi for speech only. Leave typed commands and Latin words alone.
fn word(s: &str, out: &mut String) {
    if s.is_empty() {
        return;
    }
    let familiar = match s {
        "आज" => "aaj",
        "नया" => "naya",
        "मैं" => "main",
        "में" => "mein",
        "हूँ" | "हूं" => "hoon",
        "हैं" => "hain",
        "है" => "hai",
        "नहीं" => "nahi",
        "हाँ" | "हां" => "haan",
        "और" => "aur",
        "यह" => "yeh",
        "वह" => "woh",
        "मेरा" => "mera",
        "मेरी" => "meri",
        "मेरे" => "mere",
        "मुझे" => "mujhe",
        "इसको" => "isko",
        "करना" => "karna",
        "करो" => "karo",
        "की" => "ki",
        "भी" => "bhi",
        "अभी" => "abhi",
        "फिर" => "phir",
        "क्यों" => "kyun",
        "कैसे" => "kaise",
        "जाओ" => "jao",
        "ये" => "ye",
        "खोलना" => "kholna",
        "खोलो" => "kholo",
        "खोल" => "khol",
        "चाहिए" => "chahiye",
        "दिखाओ" => "dikhao",
        "ढूँढो" | "ढूंढो" => "dhoondho",
        "बंद" => "band",
        "बाद" => "baad",
        "फाइल" | "फ़ाइल" => "file",
        "फाइल्स" | "फ़ाइल्स" => "files",
        "फोल्डर" | "फ़ोल्डर" => "folder",
        "डाउनलोड" => "download",
        "डाउनलोड्स" => "downloads",
        "टैब" => "tab",
        "न्यू" => "new",
        "क्रोम" => "Chrome",
        "गूगल" => "Google",
        "क्लॉड" => "Claude",
        "चैटजीपीटी" => "ChatGPT",
        "मीटिंग" => "meeting",
        "टाइम" => "time",
        "चेक" => "check",
        "डेट" => "date",
        "सॉर्ट" => "sort",
        "सेव" => "save",
        "ओपन" => "open",
        "क्लिक" => "click",
        "स्क्रीन" => "screen",
        "वीडियो" => "video",
        "प्लीज" | "प्लीज़" => "please",
        "सर्च" => "search",
        "सेटिंग्स" => "settings",
        _ => "",
    };
    if !familiar.is_empty() {
        out.push_str(familiar);
        return;
    }
    let mut pending = false;
    let start = out.len();
    for c in s.chars() {
        let sound = match c {
            'क' => "k",
            'ख' => "kh",
            'ग' => "g",
            'घ' => "gh",
            'ङ' => "ng",
            'च' => "ch",
            'छ' => "chh",
            'ज' => "j",
            'झ' => "jh",
            'ञ' => "ny",
            'ट' | 'त' => "t",
            'ठ' | 'थ' => "th",
            'ड' | 'द' => "d",
            'ढ' | 'ध' => "dh",
            'ण' | 'न' => "n",
            'प' => "p",
            'फ' => "ph",
            'ब' => "b",
            'भ' => "bh",
            'म' => "m",
            'य' => "y",
            'र' => "r",
            'ल' | 'ळ' => "l",
            'व' => "v",
            'श' | 'ष' => "sh",
            'स' => "s",
            'ह' => "h",
            'क़' => "q",
            'ख़' => "kh",
            'ग़' => "gh",
            'ज़' => "z",
            'ड़' => "d",
            'ढ़' => "dh",
            'फ़' => "f",
            'य़' => "y",
            _ => "",
        };
        if !sound.is_empty() {
            if pending {
                out.push('a');
            }
            out.push_str(sound);
            pending = true;
            continue;
        }
        if c == '़' {
            if out.ends_with("ph") {
                out.truncate(out.len() - 2);
                out.push('f');
            } else if out.ends_with('j') {
                out.pop();
                out.push('z');
            }
            continue;
        }
        if pending && matches!(c, 'ं' | 'ँ' | 'ः' | 'अ'..='औ') {
            out.push('a');
        }
        pending = false;
        out.push_str(match c {
            'अ' => "a",
            'आ' | 'ा' => "a",
            'इ' | 'ि' => "i",
            'ई' | 'ी' => "i",
            'उ' | 'ु' => "u",
            'ऊ' | 'ू' => "oo",
            'ऋ' | 'ृ' => "ri",
            'ए' | 'े' | 'ॅ' => "e",
            'ऐ' | 'ै' => "ai",
            'ओ' | 'ो' | 'ॉ' => "o",
            'औ' | 'ौ' => "au",
            'ं' | 'ँ' => "n",
            'ः' => "h",
            'ॐ' => "om",
            '्' => "",
            _ => "",
        });
    }
    if pending && out.len() == start + 1 {
        out.push('a');
    }
}

pub(crate) fn roman(text: &str) -> String {
    if text.is_ascii() {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut start = 0;
    for (i, c) in text.char_indices() {
        if matches!(c,'\u{0900}'..='\u{0963}'|'\u{0970}'..='\u{097f}') {
            continue;
        }
        word(&text[start..i], &mut out);
        start = i + c.len_utf8();
        match c {
            '०'..='९' => out.push((b'0' + (c as u32 - '०' as u32) as u8) as char),
            '।' | '॥' => out.push('.'),
            '’' | '‘' => out.push('\''),
            '“' | '”' => out.push('"'),
            '–' | '—' => out.push('-'),
            '…' => out.push_str("..."),
            '₹' => out.push_str("Rs "),
            '\u{200c}' | '\u{200d}' => {}
            c if c.is_ascii() => out.push(c),
            _ => {
                if !out.ends_with(' ') {
                    out.push(' ')
                }
            }
        }
    }
    word(&text[start..], &mut out);
    out.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::roman;
    #[test]
    fn mixed_commands_preserve_english_and_romanise_hindi() {
        assert_eq!(
            roman("मेरा Downloads folder खोलो।"),
            "mera Downloads folder kholo."
        );
        assert_eq!(roman("Chrome में नया tab खोलो"), "Chrome mein naya tab kholo");
        assert_eq!(
            roman("आज की meeting का time check करो"),
            "aaj ki meeting ka time check karo"
        );
        assert_eq!(
            roman("Open C:\\Demo\\Test-2.xlsx"),
            "Open C:\\Demo\\Test-2.xlsx"
        );
        assert_eq!(roman("२:३० पर save करो"), "2:30 par save karo");
        assert_eq!(roman("मुझे ये फ़ाइल दिखाओ"), "mujhe ye file dikhao");
    }
    #[test]
    fn partial_tokens_and_foreign_scripts_cannot_leak_into_roman_captions() {
        let s = "मेरी meeting ७ बजे। ख़ास ॐ 中文 میرا";
        for (i, _) in s.char_indices() {
            assert!(roman(&s[..i]).is_ascii());
        }
        assert!(roman(s).is_ascii());
    }
}
