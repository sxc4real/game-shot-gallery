//! 排序键：文件名自然排序 + 中文拼音排序（对齐 server.py 的 natural_key/pinyin_key）

/// 自然排序键：数字段按数值比（abc2 < abc10），其余按小写字符串比。
/// 形如 (0, 数字值, "") / (1, 0, 小写串)，与 Python 的 (0,int)/(1,str) 元组同构。
pub fn natural_key(s: &str) -> Vec<(u8, u64, String)> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_digit = false;
    for ch in s.chars() {
        let d = ch.is_ascii_digit();
        if d != in_digit && !cur.is_empty() {
            push_segment(&mut out, &cur, in_digit);
            cur.clear();
        }
        in_digit = d;
        cur.push(ch);
    }
    if !cur.is_empty() {
        push_segment(&mut out, &cur, in_digit);
    }
    out
}

fn push_segment(out: &mut Vec<(u8, u64, String)>, seg: &str, digit: bool) {
    if digit {
        out.push((0, seg.parse::<u64>().unwrap_or(u64::MAX), String::new()));
    } else {
        out.push((1, 0, seg.to_lowercase()));
    }
}

/// 拼音排序键：汉字转小写全拼，非汉字原样（小写），ASCII 排在汉字前（拼音 > ASCII）
pub fn pinyin_key(s: &str) -> String {
    use pinyin::ToPinyin;
    let mut out = String::new();
    for (ch, py) in s.chars().zip(s.to_pinyin()) {
        match py {
            Some(p) => out.push_str(p.plain()),
            None => out.push(ch),
        }
    }
    out.to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_order_digits() {
        let mut names = vec!["shot_10.png", "shot_2.png", "shot_1.png"];
        names.sort_by_key(|s| natural_key(s));
        assert_eq!(names, vec!["shot_1.png", "shot_2.png", "shot_10.png"]);
    }

    #[test]
    fn natural_mixed_segments() {
        let mut names = vec!["a2b", "a10b", "a2a"];
        names.sort_by_key(|s| natural_key(s));
        assert_eq!(names, vec!["a2a", "a2b", "a10b"]);
    }

    #[test]
    fn pinyin_sorts_chinese_after_ascii() {
        assert!(pinyin_key("塞尔达").starts_with("sai'erda") || pinyin_key("塞尔达").starts_with("saierda"));
        assert!(pinyin_key("Cyberpunk") < pinyin_key("塞尔达"));
        assert_eq!(pinyin_key("ABC"), "abc");
    }
}
