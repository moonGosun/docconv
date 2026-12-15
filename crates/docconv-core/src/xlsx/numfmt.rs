//! Excel 数字格式：把单元格里的数值转成显示文本。
//!
//! 支持多段格式（正数;负数;零;文本）、条件段（`[>=100]`）、颜色/区域指令、
//! 千分位、百分比、科学计数、分数以及常见的日期时间代码。

/// 内置格式代码（`numFmtId` 小于 164 的部分）。
const BUILTIN: &[(u32, &str)] = &[
    (0, "General"),
    (1, "0"),
    (2, "0.00"),
    (3, "#,##0"),
    (4, "#,##0.00"),
    (5, "\"$\"#,##0_);(\"$\"#,##0)"),
    (6, "\"$\"#,##0_);[Red](\"$\"#,##0)"),
    (7, "\"$\"#,##0.00_);(\"$\"#,##0.00)"),
    (8, "\"$\"#,##0.00_);[Red](\"$\"#,##0.00)"),
    (9, "0%"),
    (10, "0.00%"),
    (11, "0.00E+00"),
    (12, "# ?/?"),
    (13, "# ??/??"),
    (14, "mm-dd-yy"),
    (15, "d-mmm-yy"),
    (16, "d-mmm"),
    (17, "mmm-yy"),
    (18, "h:mm AM/PM"),
    (19, "h:mm:ss AM/PM"),
    (20, "h:mm"),
    (21, "h:mm:ss"),
    (22, "m/d/yy h:mm"),
    (37, "#,##0 ;(#,##0)"),
    (38, "#,##0 ;[Red](#,##0)"),
    (39, "#,##0.00;(#,##0.00)"),
    (40, "#,##0.00;[Red](#,##0.00)"),
    (41, "_(* #,##0_);_(* (#,##0);_(* \"-\"_);_(@_)"),
    (
        42,
        "_(\"$\"* #,##0_);_(\"$\"* (#,##0);_(\"$\"* \"-\"_);_(@_)",
    ),
    (43, "_(* #,##0.00_);_(* (#,##0.00);_(* \"-\"??_);_(@_)"),
    (
        44,
        "_(\"$\"* #,##0.00_);_(\"$\"* (#,##0.00);_(\"$\"* \"-\"??_);_(@_)",
    ),
    (45, "mm:ss"),
    (46, "[h]:mm:ss"),
    (47, "mmss.0"),
    (48, "##0.0E+0"),
    (49, "@"),
];

pub fn builtin_code(id: u32) -> Option<&'static str> {
    BUILTIN
        .iter()
        .find(|(builtin, _)| *builtin == id)
        .map(|(_, code)| *code)
}

/// 按格式代码格式化一个数值。日期格式按序列号换算。
pub fn format_value(value: f64, code: &str, date1904: bool) -> String {
    let sections = split_sections(code);
    if sections.is_empty() {
        return format_general(value);
    }

    // 带条件段时按条件依次匹配；不带条件时按 Excel 的段数规则选段。
    let has_condition = sections.iter().any(|section| section.condition.is_some());
    let (raw, value) = if has_condition {
        let matched = sections.iter().find(|section| {
            section
                .condition
                .is_some_and(|(condition, threshold)| condition.matches(value, threshold))
        });
        let fallback = sections.iter().find(|section| section.condition.is_none());
        match matched.or(fallback) {
            Some(section) => (section.code.as_str(), value),
            None => return format_general(value),
        }
    } else {
        match sections.len() {
            1 => (sections[0].code.as_str(), value),
            2 if value < 0.0 => (sections[1].code.as_str(), -value),
            2 => (sections[0].code.as_str(), value),
            3 if value > 0.0 => (sections[0].code.as_str(), value),
            3 if value < 0.0 => (sections[1].code.as_str(), -value),
            3 => (sections[2].code.as_str(), 0.0),
            _ if value > 0.0 => (sections[0].code.as_str(), value),
            _ if value < 0.0 => (sections[1].code.as_str(), -value),
            _ => (sections[2].code.as_str(), 0.0),
        }
    };

    format_section(value, raw, date1904)
}

fn format_section(value: f64, section: &str, date1904: bool) -> String {
    // 去掉引号、颜色、条件、区域等后，只剩累计时长 `[h]` 或货币符号时仍要输出。
    let visible = strip_literals(section);
    let trimmed = visible.trim();
    if trimmed.is_empty() {
        let raw = remove_brackets(section);
        if !raw.trim().is_empty() || section.contains("[\u{24}") {
            return unescape(section);
        }
        return String::new();
    }
    let lower = remove_brackets(section).trim().to_ascii_lowercase();
    if lower == "general" || lower == "@" {
        return format_general(value);
    }
    if is_date_code(section) {
        return format_datetime(value, section, date1904);
    }
    format_numeric(value, section)
}

// ---------------------------------------------------------------- 分段与条件

#[derive(Debug, Clone, Copy)]
enum Condition {
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
}

impl Condition {
    fn parse(content: &str) -> Option<(Self, f64)> {
        let content = content.trim();
        let candidates = [
            (">=", Self::Ge),
            ("<=", Self::Le),
            ("<>", Self::Ne),
            (">", Self::Gt),
            ("<", Self::Lt),
            ("=", Self::Eq),
        ];
        for (prefix, condition) in candidates {
            if let Some(rest) = content.strip_prefix(prefix) {
                let number = rest.trim().parse::<f64>().ok()?;
                return Some((condition, number));
            }
        }
        None
    }

    fn matches(self, value: f64, threshold: f64) -> bool {
        match self {
            Self::Lt => value < threshold,
            Self::Le => value <= threshold,
            Self::Gt => value > threshold,
            Self::Ge => value >= threshold,
            Self::Eq => value == threshold,
            Self::Ne => value != threshold,
        }
    }
}

struct Section {
    code: String,
    condition: Option<(Condition, f64)>,
}

/// 只在引号、转义和方括号之外按 `;` 分段。
fn split_sections(code: &str) -> Vec<Section> {
    let mut sections = Vec::new();
    let mut current = String::new();
    let mut chars = code.chars();
    let mut in_quote = false;
    let mut in_bracket = false;
    while let Some(ch) = chars.next() {
        match ch {
            '"' => {
                in_quote = !in_quote;
                current.push(ch);
            }
            '\\' => {
                current.push(ch);
                if let Some(next) = chars.next() {
                    current.push(next);
                }
            }
            '[' if !in_quote => {
                in_bracket = true;
                current.push(ch);
            }
            ']' if !in_quote => {
                in_bracket = false;
                current.push(ch);
            }
            ';' if !in_quote && !in_bracket => {
                sections.push(make_section(std::mem::take(&mut current)));
            }
            _ => current.push(ch),
        }
    }
    sections.push(make_section(current));
    sections
}

fn make_section(code: String) -> Section {
    let mut condition = None;
    let mut chars = code.chars().peekable();
    let mut in_quote = false;
    while let Some(ch) = chars.next() {
        match ch {
            '"' => in_quote = !in_quote,
            '\\' if !in_quote => {
                chars.next();
            }
            '[' if !in_quote => {
                let mut inner = String::new();
                for next in chars.by_ref() {
                    if next == ']' {
                        break;
                    }
                    inner.push(next);
                }
                if condition.is_none() {
                    if let Some((kind, threshold)) = Condition::parse(&inner) {
                        condition = Some((kind, threshold));
                    }
                }
            }
            _ => {}
        }
    }
    Section { code, condition }
}

fn remove_brackets(section: &str) -> String {
    let mut out = String::new();
    let mut chars = section.chars();
    let mut in_quote = false;
    while let Some(ch) = chars.next() {
        match ch {
            '"' => {
                in_quote = !in_quote;
                out.push(ch);
            }
            '\\' if !in_quote => {
                out.push(ch);
                if let Some(next) = chars.next() {
                    out.push(next);
                }
            }
            '[' if !in_quote => {
                for next in chars.by_ref() {
                    if next == ']' {
                        break;
                    }
                }
            }
            _ => out.push(ch),
        }
    }
    out
}

/// 去掉引号、转义、颜色/条件指令，只留下判断格式类型需要的骨架。
/// `[h]`、`[m]`、`[s]` 这类累计时长保留字母。
fn strip_literals(section: &str) -> String {
    let mut out = String::new();
    let mut chars = section.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => {
                for inner in chars.by_ref() {
                    if inner == '"' {
                        break;
                    }
                }
            }
            '\\' | '_' | '*' => {
                chars.next();
            }
            '[' => {
                let mut inner = String::new();
                for next in chars.by_ref() {
                    if next == ']' {
                        break;
                    }
                    inner.push(next);
                }
                let lower = inner.to_ascii_lowercase();
                let mut letters = lower.chars();
                if let Some(first) = letters.next() {
                    if matches!(first, 'h' | 'm' | 's') && letters.all(|other| other == first) {
                        out.push_str(&lower);
                    }
                }
            }
            _ => out.push(ch),
        }
    }
    out
}

fn is_date_code(section: &str) -> bool {
    let visible = strip_literals(section);
    if !visible.chars().any(|ch| {
        matches!(
            ch,
            'y' | 'Y' | 'm' | 'M' | 'd' | 'D' | 'h' | 'H' | 's' | 'S'
        )
    }) {
        return false;
    }
    // 去掉时间格式里的小数秒（`ss.00` 的 `.0`），其余数字占位符说明是数值格式。
    let chars: Vec<char> = visible.chars().collect();
    let mut index = 0;
    let mut numeric_placeholder = false;
    while index < chars.len() {
        let ch = chars[index];
        if matches!(ch, 's' | 'S') && chars.get(index + 1) == Some(&'.') {
            let mut end = index + 2;
            while chars.get(end) == Some(&'0') {
                end += 1;
            }
            if end > index + 2 {
                index = end;
                continue;
            }
        }
        if matches!(ch, '0' | '#' | '?' | 'E' | 'e' | '%') {
            numeric_placeholder = true;
        }
        index += 1;
    }
    !numeric_placeholder
}

/// 常规格式：整数不带小数点，小数最多十位。
pub fn format_general(value: f64) -> String {
    if !value.is_finite() {
        return String::new();
    }
    if value == 0.0 {
        return "0".to_owned();
    }
    let magnitude = value.abs();
    if value.fract() == 0.0 && magnitude < 1e15 {
        return format!("{}", value as i64);
    }
    if !(1e-9..1e11).contains(&magnitude) {
        return format!("{:.5E}", value);
    }
    let mut text = format!("{value:.10}");
    if text.contains('.') {
        while text.ends_with('0') {
            text.pop();
        }
        if text.ends_with('.') {
            text.pop();
        }
    }
    text
}

// ---------------------------------------------------------------- 数值格式

/// 在格式段里找到数字占位符覆盖的字节区间（跳过引号、转义与方括号）。
fn placeholder_span(section: &str) -> Option<(usize, usize)> {
    let mut chars = section.char_indices();
    let mut in_quote = false;
    let mut in_bracket = false;
    let mut start = None;
    let mut end = None;
    while let Some((index, ch)) = chars.next() {
        match ch {
            '"' => in_quote = !in_quote,
            '\\' if !in_quote => {
                chars.next();
            }
            '[' if !in_quote => in_bracket = true,
            ']' if !in_quote => in_bracket = false,
            _ if in_quote || in_bracket => {}
            '0' | '#' | '?' | '.' | ',' | '/' => {
                if start.is_none() {
                    start = Some(index);
                }
                end = Some(index + ch.len_utf8());
            }
            _ => {}
        }
    }
    let (start, end) = (start?, end?);
    let pattern = &section[start..end];
    if pattern.chars().any(|ch| matches!(ch, '0' | '#' | '?')) {
        Some((start, end))
    } else {
        None
    }
}

/// 统计格式段里有效的百分号（引号与指令中的不算）。
fn percent_count(section: &str) -> u32 {
    let mut count = 0;
    let mut chars = section.chars().peekable();
    let mut in_quote = false;
    while let Some(ch) = chars.next() {
        match ch {
            '"' => in_quote = !in_quote,
            '\\' if !in_quote => {
                chars.next();
            }
            '[' if !in_quote => {
                for next in chars.by_ref() {
                    if next == ']' {
                        break;
                    }
                }
            }
            '%' if !in_quote => count += 1,
            _ => {}
        }
    }
    count
}

fn format_numeric(value: f64, section: &str) -> String {
    let Some((start, end)) = placeholder_span(section) else {
        return unescape(section);
    };
    let pattern = &section[start..end];
    let prefix = unescape(&section[..start]);
    let suffix = unescape(&section[end..]);
    let scaled = value * 100f64.powi(percent_count(section) as i32);

    if let Some((mantissa, exponent)) = split_scientific(pattern) {
        return format!(
            "{prefix}{}{suffix}",
            format_scientific(scaled, mantissa, exponent)
        );
    }
    if pattern.contains('/') {
        if let Some(text) = format_fraction(scaled, pattern) {
            return format!("{prefix}{text}{suffix}");
        }
    }
    format!("{prefix}{}{suffix}", format_decimal(scaled, pattern))
}

fn split_scientific(pattern: &str) -> Option<(&str, &str)> {
    let bytes = pattern.as_bytes();
    for (index, ch) in pattern.char_indices() {
        if matches!(ch, 'E' | 'e') {
            let next = bytes.get(index + 1).copied();
            if matches!(next, Some(b'+') | Some(b'-')) {
                return Some((&pattern[..index], &pattern[index + 1..]));
            }
        }
    }
    None
}

fn format_scientific(value: f64, mantissa: &str, exponent: &str) -> String {
    let (integer_pattern, fraction_pattern) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let decimals = fraction_pattern
        .chars()
        .filter(|ch| matches!(ch, '0' | '#' | '?'))
        .count();
    let exponent_plus = exponent.starts_with('+');
    let min_exponent = exponent
        .chars()
        .filter(|ch| ch.is_ascii_digit())
        .count()
        .max(1);

    let sign = if value < 0.0 { "-" } else { "" };
    let magnitude = value.abs();
    let (mantissa_value, exp) = if magnitude == 0.0 {
        (0.0, 0)
    } else {
        let mut exp = magnitude.log10().floor() as i32;
        let mut mantissa_value = magnitude / 10f64.powi(exp);
        let factor = 10f64.powi(decimals as i32);
        mantissa_value = (mantissa_value * factor).round() / factor;
        if mantissa_value >= 10.0 {
            mantissa_value /= 10.0;
            exp += 1;
        }
        (mantissa_value, exp)
    };
    let _ = integer_pattern;

    let exponent_sign = if exp < 0 {
        "-"
    } else if exponent_plus {
        "+"
    } else {
        ""
    };
    format!(
        "{sign}{mantissa_value:.decimals$}E{exponent_sign}{:0width$}",
        exp.abs(),
        width = min_exponent
    )
}

/// 正负号、千分位、最少整数位、可选小数位的常规数字格式。
fn format_decimal(value: f64, pattern: &str) -> String {
    // 模式末尾的逗号是缩放指令（每 1000 一个，可出现在小数位之后）。
    let mut pattern = pattern.trim_end();
    let mut scaling = 0u32;
    while pattern.ends_with(',') {
        scaling += 1;
        pattern = pattern[..pattern.len() - 1].trim_end();
    }
    let (integer_pattern, fraction_pattern) = match pattern.split_once('.') {
        Some((integer, fraction)) => (integer, fraction),
        None => (pattern, ""),
    };

    // 整数部分末尾的逗号同样是缩放指令，其余逗号是千分位。
    let mut integer_pattern = integer_pattern.trim_end_matches([' ', '\t']);
    while integer_pattern.ends_with(',') {
        scaling += 1;
        integer_pattern = &integer_pattern[..integer_pattern.len() - 1];
    }
    let grouping = integer_pattern.contains(',');
    let min_integer_zeros = integer_pattern.chars().filter(|ch| *ch == '0').count();
    let has_integer_placeholder = integer_pattern
        .chars()
        .any(|ch| matches!(ch, '0' | '#' | '?'));

    let fraction_placeholders: Vec<char> = fraction_pattern
        .chars()
        .filter(|ch| matches!(ch, '0' | '#' | '?'))
        .collect();
    let decimals = fraction_placeholders.len();
    let last_mandatory = fraction_placeholders
        .iter()
        .rposition(|ch| *ch == '0')
        .map_or(0, |index| index + 1);

    let scaled = value / 1000f64.powi(scaling as i32);
    let factor = 10f64.powi(decimals as i32);
    let rounded = (scaled * factor).round() / factor;
    let negative = rounded < 0.0;
    let magnitude = rounded.abs();

    let formatted = format!("{magnitude:.decimals$}");
    let (digits, mut fraction) = match formatted.split_once('.') {
        Some((digits, fraction)) => (digits, fraction.to_owned()),
        None => (formatted.as_str(), String::new()),
    };

    // 可选小数位（#、?）末尾的 0 不显示，但必须保留到最后一个 `0` 占位符。
    if !fraction.is_empty() && last_mandatory < fraction_placeholders.len() {
        let mut keep = fraction.len();
        while keep > last_mandatory {
            let Some(ch) = fraction.chars().nth(keep - 1) else {
                break;
            };
            let placeholder = fraction_placeholders.get(keep - 1).copied();
            if ch != '0' || placeholder == Some('0') {
                break;
            }
            keep -= 1;
        }
        fraction.truncate(
            fraction
                .char_indices()
                .nth(keep)
                .map_or(fraction.len(), |(i, _)| i),
        );
    }

    let mut integer = digits.to_owned();
    if integer == "0" && min_integer_zeros == 0 && has_integer_placeholder && !fraction.is_empty() {
        integer.clear();
    }
    if integer.len() < min_integer_zeros {
        integer.insert_str(0, &"0".repeat(min_integer_zeros - integer.len()));
    }
    if grouping {
        integer = group_thousands(&integer);
    }

    let mut out = String::new();
    if negative {
        out.push('-');
    }
    out.push_str(&integer);
    if !fraction.is_empty() {
        out.push('.');
        out.push_str(&fraction);
    }
    out
}

fn group_thousands(digits: &str) -> String {
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// 分数格式：`# ?/?`、`# ??/??`、`?/??`。
fn format_fraction(value: f64, pattern: &str) -> Option<String> {
    let slash = pattern.find('/')?;
    let left = &pattern[..slash];
    let denominator_pattern = &pattern[slash + 1..];
    let (whole_pattern, numerator_pattern) = match left.rfind(char::is_whitespace) {
        Some(index) => (&left[..index], left[index..].trim_start()),
        None => ("", left),
    };
    let numerator_width = numerator_pattern
        .chars()
        .filter(|ch| matches!(ch, '0' | '#' | '?'))
        .count()
        .max(1);
    let denominator_width = denominator_pattern
        .chars()
        .filter(|ch| matches!(ch, '0' | '#' | '?'))
        .count()
        .max(1);
    let max_denominator = 10u32.pow(denominator_width as u32).saturating_sub(1).max(1);
    let has_whole = whole_pattern
        .chars()
        .any(|ch| matches!(ch, '0' | '#' | '?'));

    let negative = value < 0.0;
    let magnitude = value.abs();
    let max_denominator = max_denominator.min(9999);

    if !has_whole {
        let (numerator, denominator) =
            best_fraction(magnitude - magnitude.floor(), max_denominator);
        let whole = magnitude.floor();
        let numerator =
            if (numerator as f64 / denominator as f64 - (magnitude - whole)).abs() < 1e-9 {
                whole as u32 * denominator + numerator
            } else {
                numerator
            };
        let sign = if negative { "-" } else { "" };
        return Some(format!(
            "{sign}{}/{}",
            pad_fraction(numerator, numerator_pattern, numerator_width),
            pad_fraction(denominator, denominator_pattern, denominator_width),
        ));
    }

    let mut whole = magnitude.floor() as i64;
    let fraction = magnitude - magnitude.floor();
    let (numerator, denominator) = best_fraction(fraction, max_denominator);
    let (numerator, denominator) = if numerator == denominator && numerator > 0 {
        whole += 1;
        (0, 1)
    } else {
        (numerator, denominator)
    };

    let whole_text = if whole == 0 && !whole_pattern.contains('0') {
        if whole_pattern.contains('?') {
            " ".repeat(whole_pattern.chars().filter(|ch| *ch == '?').count())
        } else {
            String::new()
        }
    } else {
        let mut text = whole.to_string();
        let minimum = whole_pattern.chars().filter(|ch| *ch == '0').count();
        if text.len() < minimum {
            text.insert_str(0, &"0".repeat(minimum - text.len()));
        }
        text
    };
    let sign = if negative { "-" } else { "" };

    if numerator == 0 {
        return Some(format!("{sign}{whole_text}"));
    }
    let separator = if whole_pattern.is_empty() { "" } else { " " };
    Some(format!(
        "{sign}{whole_text}{separator}{}/{}",
        pad_fraction(numerator, numerator_pattern, numerator_width),
        pad_fraction(denominator, denominator_pattern, denominator_width),
    ))
}

fn best_fraction(value: f64, max_denominator: u32) -> (u32, u32) {
    let value = value.clamp(0.0, 1.0);
    if value <= 1e-9 {
        return (0, 1);
    }
    let mut best = (0u32, 1u32);
    let mut best_error = f64::MAX;
    for denominator in 1..=max_denominator {
        let numerator = (value * denominator as f64).round() as u32;
        if numerator > denominator {
            continue;
        }
        let error = (value - numerator as f64 / denominator as f64).abs();
        if error + 1e-12 < best_error {
            best_error = error;
            best = (numerator, denominator);
            if error < 1e-9 {
                break;
            }
        }
    }
    let divisor = greatest_common_divisor(best.0, best.1).max(1);
    (best.0 / divisor, best.1 / divisor)
}

fn greatest_common_divisor(a: u32, b: u32) -> u32 {
    if b == 0 {
        a
    } else {
        greatest_common_divisor(b, a % b)
    }
}

fn pad_fraction(value: u32, pattern: &str, width: usize) -> String {
    let text = value.to_string();
    if pattern.contains('0') && text.len() < width {
        format!("{text:0>width$}")
    } else {
        text
    }
}

/// 去掉引号、反斜杠转义与占位指令，只留下要显示的字面量。
fn unescape(section: &str) -> String {
    let mut out = String::new();
    let mut chars = section.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => {
                for inner in chars.by_ref() {
                    if inner == '"' {
                        break;
                    }
                    out.push(inner);
                }
            }
            '\\' => {
                if let Some(inner) = chars.next() {
                    out.push(inner);
                }
            }
            // `_x` 与 `*x` 只占宽度，不产生可见字符。
            '_' | '*' => {
                chars.next();
            }
            '[' => {
                let mut inner = String::new();
                for next in chars.by_ref() {
                    if next == ']' {
                        break;
                    }
                    inner.push(next);
                }
                // `[$¥-804]` 这类货币指令的第一个 `-` 之前是货币符号。
                if let Some(rest) = inner.strip_prefix('$') {
                    let symbol = rest.split('-').next().unwrap_or("");
                    out.push_str(symbol);
                }
            }
            _ => out.push(ch),
        }
    }
    out
}

// ---------------------------------------------------------------- 日期

const MONTHS: [&str; 12] = [
    "一月",
    "二月",
    "三月",
    "四月",
    "五月",
    "六月",
    "七月",
    "八月",
    "九月",
    "十月",
    "十一月",
    "十二月",
];
const WEEKDAYS: [&str; 7] = ["日", "一", "二", "三", "四", "五", "六"];

struct DateTime {
    year: i32,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
    /// 秒的小数部分，用于 `ss.00`。
    subsecond: f64,
    /// 从序列号零点起算的总秒数，用于 `[h]` 这类累计格式。
    elapsed_seconds: f64,
}

fn serial_to_datetime(serial: f64, date1904: bool) -> DateTime {
    let days = serial.floor();
    let raw_seconds = (serial - days) * 86_400.0;
    let subsecond = (raw_seconds - raw_seconds.floor()).clamp(0.0, 0.999_999);
    let mut elapsed_seconds = raw_seconds;
    // 四舍五入到整秒，避免 59.999999 这类浮点误差。
    let rounded = elapsed_seconds.round();
    if (rounded - elapsed_seconds).abs() < 1e-6 {
        elapsed_seconds = rounded;
    }
    let mut extra_days = 0.0;
    if elapsed_seconds >= 86_400.0 {
        extra_days = 1.0;
        elapsed_seconds -= 86_400.0;
    }

    // 1900 系统把 1900-02-29 当成有效日期，序列号 60 之后要往前挪一天。
    let adjusted = if date1904 {
        days + 1461.0
    } else if days >= 60.0 {
        days - 1.0
    } else {
        days
    };
    let total_days = adjusted + extra_days;

    let (year, month, day) = civil_from_days(total_days as i64);
    let seconds = elapsed_seconds.round() as u32;
    DateTime {
        year,
        month,
        day,
        hour: seconds / 3600,
        minute: (seconds % 3600) / 60,
        second: seconds % 60,
        subsecond: if extra_days > 0.0 { 0.0 } else { subsecond },
        elapsed_seconds: serial * 86_400.0,
    }
}

/// 由 1899-12-31 起算的天数换算成公历年月日。
fn civil_from_days(days: i64) -> (i32, u32, u32) {
    // 换算成自 1970-01-01 起算的天数，再走 Howard Hinnant 的 civil_from_days。
    let z = days - 25_568 + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let mp = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year } as i32, month, day)
}

fn weekday(year: i32, month: u32, day: u32) -> usize {
    // 蔡勒公式，取 0 = 周日。
    let (y, m) = if month < 3 {
        (year - 1, month + 12)
    } else {
        (year, month)
    };
    let k = y % 100;
    let j = y / 100;
    let value = (day as i32 + (13 * (m as i32 + 1)) / 5 + k + k / 4 + j / 4 - 2 * j).rem_euclid(7);
    ((value + 6) % 7) as usize
}

fn format_datetime(serial: f64, section: &str, date1904: bool) -> String {
    let value = serial_to_datetime(serial, date1904);
    let chars: Vec<char> = section.chars().collect();
    let mut out = String::new();
    let mut index = 0;
    let mut previous = ' ';

    while index < chars.len() {
        let ch = chars[index];
        let run = |index: &mut usize| {
            let start = *index;
            while *index < chars.len() && chars[*index] == ch {
                *index += 1;
            }
            *index - start
        };

        match ch {
            '"' => {
                index += 1;
                while index < chars.len() && chars[index] != '"' {
                    out.push(chars[index]);
                    index += 1;
                }
                index += 1;
            }
            '\\' => {
                if let Some(inner) = chars.get(index + 1) {
                    out.push(*inner);
                }
                index += 2;
            }
            '_' | '*' => index += 2,
            '[' => {
                let close = chars[index..].iter().position(|ch| *ch == ']');
                let inner: String = match close {
                    Some(offset) => chars[index + 1..index + offset].iter().collect(),
                    None => String::new(),
                };
                if let Some(rest) = inner.strip_prefix('$') {
                    // `[$¥-804]` 货币符号。
                    out.push_str(rest.split('-').next().unwrap_or(""));
                } else {
                    // `[h]`、`[m]`、`[s]` 表示累计时长；其余（颜色、条件）忽略。
                    let total = value.elapsed_seconds;
                    match inner.to_ascii_lowercase().as_str() {
                        "h" | "hh" => {
                            out.push_str(&format!("{}", (total / 3600.0).floor() as i64));
                            previous = 'h';
                        }
                        "m" | "mm" => {
                            out.push_str(&format!("{}", (total / 60.0).floor() as i64));
                            previous = 'm';
                        }
                        "s" | "ss" => {
                            out.push_str(&format!("{}", total.floor() as i64));
                            previous = 's';
                        }
                        _ => {}
                    }
                }
                index += close.map_or(1, |offset| offset + 1);
            }
            'y' | 'Y' => {
                let count = run(&mut index);
                out.push_str(&if count <= 2 {
                    format!("{:02}", value.year.rem_euclid(100))
                } else {
                    format!("{:04}", value.year)
                });
                previous = 'y';
            }
            'm' | 'M' => {
                let count = run(&mut index);
                // 紧跟小时或后面跟着秒的 m 表示分钟，其余表示月份。
                let is_minute = matches!(previous, 'h' | 'H')
                    || matches!(next_token(&chars, index), Some('s' | 'S'));
                if is_minute {
                    out.push_str(&pad(value.minute, count));
                } else {
                    match count {
                        1 => out.push_str(&value.month.to_string()),
                        2 => out.push_str(&pad(value.month, 2)),
                        3 => out.push_str(&format!("{}月", value.month)),
                        _ => out.push_str(MONTHS[(value.month - 1) as usize]),
                    }
                }
                previous = 'm';
            }
            'd' | 'D' => {
                let count = run(&mut index);
                match count {
                    1 => out.push_str(&value.day.to_string()),
                    2 => out.push_str(&pad(value.day, 2)),
                    3 => out.push_str(&format!(
                        "周{}",
                        WEEKDAYS[weekday(value.year, value.month, value.day)]
                    )),
                    _ => out.push_str(&format!(
                        "星期{}",
                        WEEKDAYS[weekday(value.year, value.month, value.day)]
                    )),
                }
                previous = 'd';
            }
            'h' | 'H' => {
                let count = run(&mut index);
                let hour = if has_meridiem(section) {
                    value.hour % 12
                } else {
                    value.hour
                };
                out.push_str(&pad(hour, count));
                previous = 'h';
            }
            's' | 'S' => {
                let count = run(&mut index);
                out.push_str(&pad(value.second, count));
                previous = 's';
            }
            '.' if previous == 's' => {
                // 秒的小数位（`ss.00`）。
                let mut width = 0usize;
                while chars.get(index + 1 + width) == Some(&'0') {
                    width += 1;
                }
                if width == 0 {
                    out.push('.');
                    index += 1;
                } else {
                    let scaled = (value.subsecond * 10f64.powi(width as i32) + 0.5).floor();
                    let digits = (scaled as u64) % 10u64.pow(width as u32);
                    out.push('.');
                    out.push_str(&format!("{digits:0width$}"));
                    index += 1 + width;
                }
            }
            'a' | 'A' if starts_with_ignore_case(&chars, index, "AM/PM") => {
                out.push_str(if value.hour < 12 { "上午" } else { "下午" });
                index += 5;
            }
            'a' | 'A' if starts_with_ignore_case(&chars, index, "A/P") => {
                out.push_str(if value.hour < 12 { "上" } else { "下" });
                index += 3;
            }
            _ => {
                out.push(ch);
                index += 1;
            }
        }
    }
    out
}

/// 下一个日期占位符，跳过分隔符与字面量。
fn next_token(chars: &[char], mut index: usize) -> Option<char> {
    while index < chars.len() {
        match chars[index] {
            'y' | 'Y' | 'm' | 'M' | 'd' | 'D' | 'h' | 'H' | 's' | 'S' => return Some(chars[index]),
            '"' => {
                index += 1;
                while index < chars.len() && chars[index] != '"' {
                    index += 1;
                }
                index += 1;
            }
            '[' => {
                while index < chars.len() && chars[index] != ']' {
                    index += 1;
                }
                index += 1;
            }
            '\\' | '_' | '*' => index += 2,
            _ => index += 1,
        }
    }
    None
}

fn starts_with_ignore_case(chars: &[char], index: usize, prefix: &str) -> bool {
    chars
        .get(index..index + prefix.chars().count())
        .is_some_and(|rest| {
            rest.iter()
                .zip(prefix.chars())
                .all(|(left, right)| left.eq_ignore_ascii_case(&right))
        })
}

fn has_meridiem(section: &str) -> bool {
    let upper = section.to_ascii_uppercase();
    upper.contains("AM/PM") || upper.contains("A/P")
}

fn pad(value: u32, width: usize) -> String {
    if width <= 1 {
        value.to_string()
    } else {
        format!("{value:0width$}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn general_keeps_integers_clean() {
        assert_eq!(format_general(42.0), "42");
        assert_eq!(format_general(1.5), "1.5");
        assert_eq!(format_general(0.0), "0");
    }

    #[test]
    fn numeric_patterns() {
        assert_eq!(format_value(1234.5, "#,##0.00", false), "1,234.50");
        assert_eq!(format_value(0.256, "0%", false), "26%");
        assert_eq!(format_value(0.256, "0.0%", false), "25.6%");
        assert_eq!(format_value(-3.0, "0.00", false), "-3.00");
        assert_eq!(format_value(12.0, "\"¥\"#,##0.00", false), "¥12.00");
    }

    #[test]
    fn dates_use_the_1900_epoch() {
        assert_eq!(format_value(1.0, "yyyy-mm-dd", false), "1900-01-01");
        assert_eq!(format_value(61.0, "yyyy-mm-dd", false), "1900-03-01");
        assert_eq!(format_value(45_000.0, "yyyy-mm-dd", false), "2023-03-15");
        assert_eq!(format_value(45_000.5, "hh:mm", false), "12:00");
        assert_eq!(format_value(45_000.75, "h:mm AM/PM", false), "6:00 下午");
    }

    #[test]
    fn sections_handle_signs_zero_and_literals() {
        let code = "#,##0.00;(#,##0.00);\"—\"";
        assert_eq!(format_value(1234.5, code, false), "1,234.50");
        assert_eq!(format_value(-1234.5, code, false), "(1,234.50)");
        assert_eq!(format_value(0.0, code, false), "—");
        assert_eq!(format_value(0.0, "0.00;-0.00;\"-\"", false), "-");
        assert_eq!(format_value(-5.0, "#,##0 ;(#,##0)", false), "(5)");
    }

    #[test]
    fn conditional_sections() {
        let code = "[>=100][Green]0;[<0][Red]0.0;0.00";
        assert_eq!(format_value(150.0, code, false), "150");
        assert_eq!(format_value(-1.5, code, false), "-1.5");
        assert_eq!(format_value(50.0, code, false), "50.00");
    }

    #[test]
    fn optional_decimals_and_scaling() {
        assert_eq!(format_value(1.5, "0.##", false), "1.5");
        assert_eq!(format_value(2.0, "0.##", false), "2");
        assert_eq!(format_value(2.004, "0.00", false), "2.00");
        assert_eq!(format_value(0.5, "#.##", false), ".5");
        assert_eq!(format_value(1_234_567.0, "#,##0,", false), "1,235");
        assert_eq!(format_value(12_000.0, "0.0,", false), "12.0");
    }

    #[test]
    fn scientific_and_fractions() {
        assert_eq!(format_value(12345.0, "0.00E+00", false), "1.23E+04");
        assert_eq!(format_value(0.00123, "0.0E+00", false), "1.2E-03");
        assert_eq!(format_value(1.5, "# ?/?", false), "1 1/2");
        assert_eq!(format_value(0.5, "# ?/?", false), " 1/2");
        assert_eq!(format_value(2.25, "# ??/??", false), "2 1/4");
        assert_eq!(format_value(1.5, "?/?", false), "3/2");
    }

    #[test]
    fn elapsed_time_and_fractional_seconds() {
        assert_eq!(format_value(1.5, "[h]:mm:ss", false), "36:00:00");
        assert_eq!(format_value(45_000.5, "[h]:mm", false), "1080012:00");
        assert_eq!(format_value(45_000.25, "mm:ss", false), "00:00");
        assert_eq!(
            format_value(0.5 + 1.0 / 86_400.0, "h:mm:ss.00", false),
            "12:00:01.00"
        );
        assert_eq!(format_value(0.0, "[h]:mm", false), "0:00");
        assert_eq!(format_value(0.5, "[h]", false), "12");
    }

    #[test]
    fn currency_bracket_directives() {
        assert_eq!(format_value(12.0, "[$¥-804]#,##0.00", false), "¥12.00");
        assert_eq!(format_value(12.0, "[Red][$€-407]#,##0", false), "€12");
        assert_eq!(format_value(12.0, "[\u{4e2d}\u{56fd}]0", false), "12");
        assert_eq!(format_value(12.0, "\"m\"0.00", false), "m12.00");
        let _ = format_value(0.0, "0.00%;0.00%", false);
        assert_eq!(format_value(0.5, "0.00%", false), "50.00%");
        assert_eq!(format_value(12.0, "0 \"days\"", false), "12 days");
    }

    #[test]
    fn date_minute_tokens() {
        assert_eq!(format_value(45_000.0, "yyyy-mm-dd", false), "2023-03-15");
        assert_eq!(format_value(45_000.0, "d-mmm-yy", false), "15-3月-23");
        assert_eq!(format_value(45_009.25, "mm:ss", false), "00:00");
        assert_eq!(format_value(45_009.25, "hh:mm:ss", false), "06:00:00");
        assert_eq!(format_value(45_000.0, "yyyy/mm/dd", false), "2023/03/15");
        assert_eq!(format_value(45_009.0, "m/d/yy h:mm", false), "3/24/23 0:00");
    }
}
