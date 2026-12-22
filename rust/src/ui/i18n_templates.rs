// Display only. Match fixed separators, never interpret captured paths or app
// names as format strings. Exact translations and ASCII bypass this function.
fn render_template_with(line: &str, patterns: &[(char, &[&str], &[(&str, usize)])]) -> Option<String> {
    if line.len() > 8192 {
        return None;
    }
    let first = line.chars().next()?;
    for key in [first, '\0'] {
        let start = patterns.partition_point(|(c, _, _)| *c < key);
        for &(initial, parts, output) in &patterns[start..] {
            if initial != key {
                break;
            }
            if !line.starts_with(parts[0]) || !line.ends_with(parts[parts.len() - 1]) {
                continue;
            }
            let mut values = [""; 16];
            let mut tail = &line[parts[0].len()..];
            let mut count = 0;
            for &sep in &parts[1..] {
                let Some((value, rest)) = (if count + 2 == parts.len() {
                    tail.strip_suffix(sep).map(|s| (s, ""))
                } else {
                    tail.split_once(sep)
                }) else {
                    break;
                };
                values[count] = value;
                count += 1;
                tail = rest;
            }
            if count + 1 != parts.len() {
                continue;
            }
            let mut result = String::with_capacity(line.len());
            for &(literal, slot) in output {
                result.push_str(literal);
                if slot < count {
                    result.push_str(values[slot]);
                }
            }
            return Some(result);
        }
    }
    None
}

fn render_template(line: &str) -> Option<String> {
    render_template_with(line, EN_PATTERNS)
}

fn render_template_ru(line: &str) -> Option<String> {
    render_template_with(line, RU_PATTERNS)
}
