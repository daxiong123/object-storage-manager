//! 本地纯 Rust 代码格式化（design.md §3.12）：JSON / XML(HTML/SVG) / YAML / TOML / CSS / SQL。
//!
//! 格式化只改编辑器缓冲（不直接写云端）；解析失败返回行列诊断，由预览层内联展示，
//! 不弹窗、不丢编辑内容。每个 formatter 都是纯函数，单测锁住常见输入与错误路径。

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CodeDiagnostic {
    pub line: usize,
    pub column: usize,
    pub message: String,
}

impl CodeDiagnostic {
    fn new(line: usize, column: usize, message: impl Into<String>) -> Self {
        Self {
            line: line.max(1),
            column: column.max(1),
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CodeFormat {
    Json,
    Xml,
    Yaml,
    Toml,
    Css,
    Sql,
}

impl CodeFormat {
    /// 预览语言名（`syntax_language`）→ 可格式化种类；普通纯文本返回 None。
    pub(super) fn from_language(language: &str) -> Option<Self> {
        match language {
            "json" => Some(Self::Json),
            "xml" | "html" | "svg" => Some(Self::Xml),
            "yaml" => Some(Self::Yaml),
            "toml" => Some(Self::Toml),
            "css" => Some(Self::Css),
            "sql" => Some(Self::Sql),
            _ => None,
        }
    }

    /// 是否支持单行压缩（仅 JSON / XML）。
    pub(super) fn can_minify(self) -> bool {
        matches!(self, Self::Json | Self::Xml)
    }

    pub(super) fn format(self, input: &str) -> Result<String, CodeDiagnostic> {
        match self {
            Self::Json => json_format(input, false),
            Self::Xml => xml_format(input, false),
            Self::Yaml => yaml_format(input),
            Self::Toml => toml_format(input),
            Self::Css => css_format(input),
            Self::Sql => sql_format(input),
        }
    }

    pub(super) fn minify(self, input: &str) -> Result<String, CodeDiagnostic> {
        match self {
            Self::Json => json_format(input, true),
            Self::Xml => xml_format(input, true),
            _ => Err(CodeDiagnostic::new(1, 1, "该格式不支持单行压缩")),
        }
    }
}

fn line_col_of(input: &str, byte_offset: usize) -> (usize, usize) {
    let mut line = 1usize;
    let mut col = 1usize;
    for (ix, ch) in input.char_indices() {
        if ix >= byte_offset {
            break;
        }
        if ch == '\n' {
            line += 1;
            col = 1;
        } else {
            col += 1;
        }
    }
    (line, col)
}

// ---------------------------------------------------------------------------
// JSON：保序递归下降（保留原始字符串/数字字面量，不改变键顺序）
// ---------------------------------------------------------------------------

struct JsonParser<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
    out: String,
    minify: bool,
}

impl<'a> JsonParser<'a> {
    fn new(src: &'a str, minify: bool) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
            out: String::with_capacity(src.len() + 64),
            minify,
        }
    }

    fn err(&self, pos: usize, message: &str) -> CodeDiagnostic {
        let (line, column) = line_col_of(self.src, pos.min(self.src.len()));
        CodeDiagnostic::new(line, column, message)
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while let Some(b) = self.peek() {
            if matches!(b, b' ' | b'\n' | b'\r' | b'\t') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn newline(&mut self, depth: usize) {
        if !self.minify {
            self.out.push('\n');
            for _ in 0..depth {
                self.out.push_str("  ");
            }
        }
    }

    fn parse_string(&mut self) -> Result<String, CodeDiagnostic> {
        let start = self.pos;
        debug_assert_eq!(self.peek(), Some(b'"'));
        self.pos += 1;
        loop {
            match self.peek() {
                None => return Err(self.err(start, "字符串未闭合")),
                Some(b'\\') => {
                    self.pos += 1;
                    match self.peek() {
                        Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => {
                            self.pos += 1
                        }
                        Some(b'u') => {
                            self.pos += 1;
                            for _ in 0..4 {
                                match self.peek() {
                                    Some(c) if c.is_ascii_hexdigit() => self.pos += 1,
                                    _ => return Err(self.err(self.pos, "非法 \\u 转义")),
                                }
                            }
                        }
                        _ => return Err(self.err(self.pos, "非法转义字符")),
                    }
                }
                Some(b'"') => {
                    self.pos += 1;
                    return Ok(self.src[start..self.pos].to_string());
                }
                Some(b) if b < 0x20 => {
                    if b == b'\n' || b == b'\r' || b == b'\t' {
                        return Err(self.err(self.pos, "字符串中不允许裸换行/制表符"));
                    }
                    self.pos += 1;
                }
                Some(_) => self.pos += 1,
            }
        }
    }

    fn parse_number(&mut self) -> Result<String, CodeDiagnostic> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.peek() {
            Some(b'0') => self.pos += 1,
            Some(c) if c.is_ascii_digit() => {
                while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
                    self.pos += 1;
                }
            }
            _ => return Err(self.err(start, "非法数字")),
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            if !matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
                return Err(self.err(self.pos, "小数点后缺少数字"));
            }
            while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
                return Err(self.err(self.pos, "指数部分缺少数字"));
            }
            while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        Ok(self.src[start..self.pos].to_string())
    }

    fn parse_keyword(&mut self, word: &str) -> Result<(), CodeDiagnostic> {
        if self.src[self.pos..].starts_with(word) {
            self.pos += word.len();
            Ok(())
        } else {
            Err(self.err(self.pos, "非法字面量"))
        }
    }

    fn parse_value(&mut self, depth: usize) -> Result<(), CodeDiagnostic> {
        self.skip_ws();
        match self.peek() {
            Some(b'{') => self.parse_object(depth),
            Some(b'[') => self.parse_array(depth),
            Some(b'"') => {
                let s = self.parse_string()?;
                self.out.push_str(&s);
                Ok(())
            }
            Some(b't') => {
                self.parse_keyword("true")?;
                self.out.push_str("true");
                Ok(())
            }
            Some(b'f') => {
                self.parse_keyword("false")?;
                self.out.push_str("false");
                Ok(())
            }
            Some(b'n') => {
                self.parse_keyword("null")?;
                self.out.push_str("null");
                Ok(())
            }
            Some(c) if c == b'-' || c.is_ascii_digit() => {
                let n = self.parse_number()?;
                self.out.push_str(&n);
                Ok(())
            }
            Some(_) => Err(self.err(self.pos, "非法值")),
            None => Err(self.err(self.pos, "意外结束：缺少值")),
        }
    }

    fn parse_object(&mut self, depth: usize) -> Result<(), CodeDiagnostic> {
        self.out.push('{');
        self.pos += 1;
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.out.push('}');
            self.pos += 1;
            return Ok(());
        }
        let mut first = true;
        loop {
            self.skip_ws();
            if !first {
                match self.peek() {
                    Some(b',') => {
                        self.out.push(',');
                        self.pos += 1;
                        self.skip_ws();
                    }
                    Some(b'}') => {
                        self.newline(depth);
                        self.out.push('}');
                        self.pos += 1;
                        return Ok(());
                    }
                    _ => return Err(self.err(self.pos, "对象成员之间缺少逗号或 }")),
                }
            }
            first = false;
            self.newline(depth + 1);
            if self.peek() != Some(b'"') {
                return Err(self.err(self.pos, "对象键必须是字符串"));
            }
            let key = self.parse_string()?;
            self.out.push_str(&key);
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(self.err(self.pos, "对象键后缺少 :"));
            }
            self.pos += 1;
            self.out.push(':');
            if !self.minify {
                self.out.push(' ');
            }
            self.parse_value(depth + 1)?;
        }
    }

    fn parse_array(&mut self, depth: usize) -> Result<(), CodeDiagnostic> {
        self.out.push('[');
        self.pos += 1;
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.out.push(']');
            self.pos += 1;
            return Ok(());
        }
        let mut first = true;
        loop {
            self.skip_ws();
            if !first {
                match self.peek() {
                    Some(b',') => {
                        self.out.push(',');
                        self.pos += 1;
                    }
                    Some(b']') => {
                        self.newline(depth);
                        self.out.push(']');
                        self.pos += 1;
                        return Ok(());
                    }
                    _ => return Err(self.err(self.pos, "数组元素之间缺少逗号或 ]")),
                }
            }
            first = false;
            self.newline(depth + 1);
            self.parse_value(depth + 1)?;
        }
    }

    fn finish(&mut self) -> Result<String, CodeDiagnostic> {
        self.parse_value(0)?;
        self.skip_ws();
        if self.pos < self.bytes.len() {
            return Err(self.err(self.pos, "JSON 值之后存在多余内容"));
        }
        Ok(std::mem::take(&mut self.out))
    }
}

fn json_format(input: &str, minify: bool) -> Result<String, CodeDiagnostic> {
    let mut parser = JsonParser::new(input, minify);
    let out = parser.finish()?;
    Ok(format!("{out}\n"))
}

// ---------------------------------------------------------------------------
// XML / HTML / SVG：标签栈校验 + 缩进美化 / 单行压缩
// ---------------------------------------------------------------------------

struct XmlNode {
    kind: XmlNodeKind,
    line: usize,
    col: usize,
}

enum XmlNodeKind {
    Open(String),
    Close(String),
    SelfClose(String),
    Text(String),
    Raw(String),
}

const VOID_HTML_TAGS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

fn xml_tag_name(tag_body: &str) -> &str {
    tag_body
        .trim_start_matches(|c: char| c.is_whitespace() || c == '/')
        .split(|c: char| c.is_whitespace() || c == '/' || c == '>')
        .next()
        .unwrap_or("")
}

fn xml_format(input: &str, minify: bool) -> Result<String, CodeDiagnostic> {
    let bytes = input.as_bytes();
    let mut pos = 0usize;
    let mut nodes: Vec<XmlNode> = Vec::new();
    while pos < bytes.len() {
        if bytes[pos] == b'<' {
            let start = pos;
            if input[start..].starts_with("<!--") {
                match input[start + 4..].find("-->") {
                    Some(rel) => {
                        let end = start + 4 + rel + 3;
                        nodes.push(XmlNode {
                            kind: XmlNodeKind::Raw(input[start..end].to_string()),
                            line: line_col_of(input, start).0,
                            col: line_col_of(input, start).1,
                        });
                        pos = end;
                    }
                    None => {
                        let (l, c) = line_col_of(input, start);
                        return Err(CodeDiagnostic::new(l, c, "注释未闭合（<!-- 缺少 -->）"));
                    }
                }
                continue;
            }
            if input[start..].starts_with("<![CDATA[") {
                match input[start + 9..].find("]]>") {
                    Some(rel) => {
                        let end = start + 9 + rel + 3;
                        nodes.push(XmlNode {
                            kind: XmlNodeKind::Raw(input[start..end].to_string()),
                            line: line_col_of(input, start).0,
                            col: line_col_of(input, start).1,
                        });
                        pos = end;
                    }
                    None => {
                        let (l, c) = line_col_of(input, start);
                        return Err(CodeDiagnostic::new(l, c, "CDATA 未闭合"));
                    }
                }
                continue;
            }
            if input[start..].starts_with("<?") || input[start..].starts_with("<!") {
                // doctype / processing instruction：原样保留到 `>`
                let mut end = start + 2;
                let mut in_quote: Option<u8> = None;
                while end < bytes.len() {
                    let b = bytes[end];
                    if let Some(q) = in_quote {
                        if b == q {
                            in_quote = None;
                        }
                    } else if b == b'"' || b == b'\'' {
                        in_quote = Some(b);
                    } else if b == b'>' {
                        break;
                    }
                    end += 1;
                }
                if end >= bytes.len() {
                    let (l, c) = line_col_of(input, start);
                    return Err(CodeDiagnostic::new(l, c, "处理指令/DOCTYPE 未闭合"));
                }
                nodes.push(XmlNode {
                    kind: XmlNodeKind::Raw(input[start..=end].to_string()),
                    line: line_col_of(input, start).0,
                    col: line_col_of(input, start).1,
                });
                pos = end + 1;
                continue;
            }
            // 普通标签：扫描到不在引号里的 `>`
            let mut end = start + 1;
            let mut in_quote: Option<u8> = None;
            while end < bytes.len() {
                let b = bytes[end];
                if let Some(q) = in_quote {
                    if b == q {
                        in_quote = None;
                    }
                } else if b == b'"' || b == b'\'' {
                    in_quote = Some(b);
                } else if b == b'>' {
                    break;
                }
                end += 1;
            }
            if end >= bytes.len() {
                let (l, c) = line_col_of(input, start);
                return Err(CodeDiagnostic::new(l, c, "标签未闭合（缺少 >）"));
            }
            let raw = &input[start..=end];
            let inner = raw[1..raw.len() - 1].trim();
            let (l, c) = line_col_of(input, start);
            let kind = if let Some(name) = inner.strip_prefix('/') {
                XmlNodeKind::Close(name.trim().to_string())
            } else if inner.ends_with('/') {
                XmlNodeKind::SelfClose(raw.to_string())
            } else {
                let name = xml_tag_name(inner).to_ascii_lowercase();
                if VOID_HTML_TAGS.contains(&name.as_str()) {
                    XmlNodeKind::SelfClose(raw.to_string())
                } else {
                    XmlNodeKind::Open(raw.to_string())
                }
            };
            nodes.push(XmlNode {
                kind,
                line: l,
                col: c,
            });
            pos = end + 1;
            continue;
        }
        // 文本节点：到下一个 `<` 为止
        let start = pos;
        while pos < bytes.len() && bytes[pos] != b'<' {
            pos += 1;
        }
        let text = &input[start..pos];
        if !text.trim().is_empty() {
            nodes.push(XmlNode {
                kind: XmlNodeKind::Text(text.trim().to_string()),
                line: line_col_of(input, start).0,
                col: line_col_of(input, start).1,
            });
        }
    }

    // 标签栈校验
    let mut stack: Vec<(String, usize, usize)> = Vec::new();
    for node in &nodes {
        match &node.kind {
            XmlNodeKind::Open(raw) => {
                let body = raw.trim_start_matches('<');
                let name = xml_tag_name(body).to_string();
                stack.push((name.to_ascii_lowercase(), node.line, node.col));
            }
            XmlNodeKind::Close(name) => {
                let Some((open, open_line, open_col)) = stack.pop() else {
                    return Err(CodeDiagnostic::new(
                        node.line,
                        node.col,
                        format!("多余的结束标签 </{name}>"),
                    ));
                };
                if !open.eq_ignore_ascii_case(name) {
                    return Err(CodeDiagnostic::new(
                        node.line,
                        node.col,
                        format!(
                            "结束标签 </{name}> 与起始标签 <{open}> 不匹配（始于第 {open_line} 行第 {open_col} 列）"
                        ),
                    ));
                }
            }
            _ => {}
        }
    }
    if let Some((name, line, col)) = stack.pop() {
        return Err(CodeDiagnostic::new(
            line,
            col,
            format!("标签 <{name}> 未闭合"),
        ));
    }

    if minify {
        let mut out = String::new();
        for node in &nodes {
            match &node.kind {
                XmlNodeKind::Open(raw) | XmlNodeKind::SelfClose(raw) => out.push_str(raw.trim()),
                XmlNodeKind::Close(name) => {
                    out.push_str("</");
                    out.push_str(name);
                    out.push('>');
                }
                XmlNodeKind::Text(text) => out.push_str(text.trim()),
                XmlNodeKind::Raw(raw) => out.push_str(raw.trim()),
            }
        }
        return Ok(format!("{out}\n"));
    }

    // 美化：只在叶子文本节点处保持内联，其余一层一行
    let mut out = String::new();
    let mut depth = 0usize;
    let mut i = 0usize;
    while i < nodes.len() {
        let node = &nodes[i];
        match &node.kind {
            XmlNodeKind::Open(raw) => {
                // 叶子：<tag>text</tag>（或 <tag></tag>）
                if i + 2 < nodes.len()
                    && matches!(nodes[i + 1].kind, XmlNodeKind::Text(_))
                    && matches!(&nodes[i + 2].kind, XmlNodeKind::Close(c) if c.eq_ignore_ascii_case(xml_tag_name(raw.trim_start_matches('<'))))
                    && let XmlNodeKind::Text(text) = &nodes[i + 1].kind
                {
                    if !out.is_empty() {
                        out.push('\n');
                    }
                    out.push_str(&"  ".repeat(depth));
                    out.push_str(raw.trim());
                    out.push_str(text);
                    out.push_str("</");
                    out.push_str(xml_tag_name(raw.trim_start_matches('<')));
                    out.push('>');
                    i += 3;
                    continue;
                }
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(&"  ".repeat(depth));
                out.push_str(raw.trim());
                depth += 1;
            }
            XmlNodeKind::Close(name) => {
                depth = depth.saturating_sub(1);
                out.push('\n');
                out.push_str(&"  ".repeat(depth));
                out.push_str("</");
                out.push_str(name);
                out.push('>');
            }
            XmlNodeKind::SelfClose(raw) | XmlNodeKind::Raw(raw) => {
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(&"  ".repeat(depth));
                out.push_str(raw.trim());
            }
            XmlNodeKind::Text(text) => {
                out.push_str(text);
            }
        }
        i += 1;
    }
    Ok(format!("{out}\n"))
}

// ---------------------------------------------------------------------------
// YAML：按原始缩进层级重整为 2 空格缩进（不改变行内容）
// ---------------------------------------------------------------------------

fn yaml_format(input: &str) -> Result<String, CodeDiagnostic> {
    let mut out = String::new();
    let mut levels: Vec<usize> = vec![0];
    for (ix, raw_line) in input.lines().enumerate() {
        let line = raw_line.trim_end();
        if line.trim().is_empty() {
            out.push('\n');
            continue;
        }
        let indent = line.len() - line.trim_start_matches(' ').len();
        let content = &line[indent..];
        if content.starts_with('\t') {
            return Err(CodeDiagnostic::new(
                ix + 1,
                1,
                "YAML 不允许用制表符缩进，请改用空格",
            ));
        }
        if indent >= raw_line.len() && !content.is_empty() {
            // 前导含不可见字符
        }
        let level = match levels.iter().rposition(|&l| l == indent) {
            Some(pos) => pos,
            None => {
                while levels.last().is_some_and(|&l| l > indent) {
                    levels.pop();
                }
                if levels.last().copied().unwrap_or(0) < indent {
                    levels.push(indent);
                }
                levels.len() - 1
            }
        };
        out.push_str(&"  ".repeat(level));
        out.push_str(content);
        out.push('\n');
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// TOML：规范 `key = value` 等号间距与段落空行
// ---------------------------------------------------------------------------

fn toml_split_comment(line: &str) -> (&str, &str) {
    let mut in_str: Option<u8> = None;
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        match in_str {
            Some(q) => {
                if b == b'\\' && q == b'"' {
                    i += 2;
                    continue;
                }
                if b == q {
                    in_str = None;
                }
            }
            None => {
                if b == b'"' || b == b'\'' {
                    in_str = Some(b);
                } else if b == b'#' {
                    return (&line[..i], &line[i..]);
                }
            }
        }
        i += 1;
    }
    (line, "")
}

fn toml_normalize_kv(body: &str) -> String {
    // 只在引号外的第一个 `=` 两侧规范为 ` = `
    let bytes = body.as_bytes();
    let mut in_str: Option<u8> = None;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        match in_str {
            Some(q) => {
                if b == b'\\' && q == b'"' {
                    i += 2;
                    continue;
                }
                if b == q {
                    in_str = None;
                }
            }
            None => {
                if b == b'"' || b == b'\'' {
                    in_str = Some(b);
                } else if b == b'=' {
                    let key = body[..i].trim_end();
                    let value = body[i + 1..].trim_start();
                    return format!("{key} = {value}");
                }
            }
        }
        i += 1;
    }
    body.trim_end().to_string()
}

fn toml_format(input: &str) -> Result<String, CodeDiagnostic> {
    let mut out = String::new();
    let mut in_multiline: Option<&'static str> = None;
    for (ix, raw_line) in input.lines().enumerate() {
        let line = raw_line.trim_end();
        if let Some(delim) = in_multiline {
            out.push_str(line);
            out.push('\n');
            if line.contains(delim) {
                in_multiline = None;
            }
            continue;
        }
        let trimmed = line.trim_start();
        if trimmed.is_empty() {
            out.push('\n');
            continue;
        }
        if trimmed.starts_with('#') {
            out.push_str(line);
            out.push('\n');
            continue;
        }
        if trimmed.starts_with('[') {
            if !trimmed.ends_with(']') {
                return Err(CodeDiagnostic::new(
                    ix + 1,
                    trimmed.len().max(1),
                    "表头应以 ] 结尾",
                ));
            }
            if !out.is_empty() && !out.ends_with("\n\n") {
                out.push('\n');
            }
            out.push_str(trimmed);
            out.push('\n');
            continue;
        }
        let (body, comment) = toml_split_comment(trimmed);
        let normalized = toml_normalize_kv(body.trim_end());
        out.push_str(&normalized);
        if !comment.is_empty() {
            if !normalized.is_empty() {
                out.push(' ');
            }
            out.push_str(comment);
        }
        // 多行字符串/多行数组的起始：后续行原样透传到结束
        let after_eq = normalized
            .split_once('=')
            .map(|(_, v)| v.trim())
            .unwrap_or("");
        if after_eq.starts_with("\"\"\"") && after_eq.matches("\"\"\"").count() == 1 {
            in_multiline = Some("\"\"\"");
        } else if after_eq.starts_with("'''") && after_eq.matches("'''").count() == 1 {
            in_multiline = Some("'''");
        }
        out.push('\n');
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// CSS：括号/分号缩进格式化
// ---------------------------------------------------------------------------

fn css_format(input: &str) -> Result<String, CodeDiagnostic> {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::new();
    let mut indent = 0usize;
    let mut buf = String::new();
    let mut i = 0usize;
    let mut last_was_decl_end = false;
    let flush_selector = |out: &mut String, buf: &mut String, indent: usize| {
        let text = buf.trim();
        if !text.is_empty() {
            out.push_str(&"  ".repeat(indent));
            out.push_str(text);
            out.push('\n');
        }
        buf.clear();
    };
    while i < chars.len() {
        let ch = chars[i];
        // 注释原样保留
        if ch == '/' && chars.get(i + 1) == Some(&'*') {
            let start = i;
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            if i + 1 >= chars.len() {
                let (l, c) = line_col_of(input, 0);
                let _ = (l, c);
                return Err(CodeDiagnostic::new(
                    input.matches('\n').count() + 1,
                    1,
                    "CSS 注释未闭合（/* 缺少 */）",
                ));
            }
            i += 2;
            let comment: String = chars[start..i].iter().collect();
            buf.push_str(&comment);
            continue;
        }
        if ch == '"' || ch == '\'' {
            let quote = ch;
            buf.push(ch);
            i += 1;
            while i < chars.len() && chars[i] != quote {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    buf.push(chars[i]);
                    i += 1;
                }
                buf.push(chars[i]);
                i += 1;
            }
            if i >= chars.len() {
                return Err(CodeDiagnostic::new(
                    input.matches('\n').count() + 1,
                    1,
                    "CSS 字符串未闭合",
                ));
            }
            buf.push(chars[i]);
            i += 1;
            continue;
        }
        match ch {
            '{' => {
                flush_selector(&mut out, &mut buf, indent);
                out.push_str(&"  ".repeat(indent));
                out.push_str("{\n");
                indent += 1;
                last_was_decl_end = false;
            }
            '}' => {
                let text = buf.trim();
                if !text.is_empty() {
                    out.push_str(&"  ".repeat(indent));
                    out.push_str(&normalize_css_decl(text));
                    out.push_str(";\n");
                    buf.clear();
                }
                if indent == 0 {
                    let (l, c) = line_col_of(input, char_offset(&chars, i));
                    return Err(CodeDiagnostic::new(l, c, "多余的 }"));
                }
                indent -= 1;
                out.push_str(&"  ".repeat(indent));
                out.push_str("}\n");
                last_was_decl_end = true;
            }
            ';' => {
                let text = buf.trim();
                if !text.is_empty() {
                    out.push_str(&"  ".repeat(indent));
                    out.push_str(&normalize_css_decl(text));
                    out.push_str(";\n");
                    buf.clear();
                }
                last_was_decl_end = true;
            }
            '\n' | '\r' => {
                if !buf.trim().is_empty() && !buf.ends_with(' ') {
                    buf.push(' ');
                }
            }
            _ => {
                if last_was_decl_end && !ch.is_whitespace() {
                    last_was_decl_end = false;
                }
                buf.push(ch);
            }
        }
        i += 1;
    }
    let tail = buf.trim();
    if !tail.is_empty() {
        out.push_str(&"  ".repeat(indent));
        out.push_str(tail);
        out.push('\n');
    }
    if indent != 0 {
        return Err(CodeDiagnostic::new(
            input.matches('\n').count() + 1,
            1,
            "存在未闭合的 {",
        ));
    }
    Ok(out)
}

fn char_offset(chars: &[char], char_ix: usize) -> usize {
    chars[..char_ix.min(chars.len())]
        .iter()
        .map(|c| c.len_utf8())
        .sum()
}

/// CSS 声明 `prop: value`：在引号外第一个冒号后补一个空格，去掉多余空白。
fn normalize_css_decl(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut in_str: Option<u8> = None;
    for (i, &b) in bytes.iter().enumerate() {
        match in_str {
            Some(q) => {
                if b == q {
                    in_str = None;
                }
            }
            None => {
                if b == b'"' || b == b'\'' {
                    in_str = Some(b);
                } else if b == b':' {
                    let prop = text[..i].trim_end();
                    let value = text[i + 1..].trim_start();
                    return format!("{prop}: {value}");
                }
            }
        }
    }
    text.to_string()
}

// ---------------------------------------------------------------------------
// SQL：关键字大写 + 主要子句前换行
// ---------------------------------------------------------------------------

const SQL_KEYWORDS: &[&str] = &[
    "SELECT",
    "FROM",
    "WHERE",
    "AND",
    "OR",
    "NOT",
    "NULL",
    "IS",
    "IN",
    "LIKE",
    "BETWEEN",
    "ORDER",
    "BY",
    "GROUP",
    "HAVING",
    "LIMIT",
    "OFFSET",
    "JOIN",
    "LEFT",
    "RIGHT",
    "INNER",
    "OUTER",
    "ON",
    "AS",
    "INSERT",
    "INTO",
    "VALUES",
    "UPDATE",
    "SET",
    "DELETE",
    "CREATE",
    "TABLE",
    "INDEX",
    "VIEW",
    "DROP",
    "ALTER",
    "ADD",
    "COLUMN",
    "PRIMARY",
    "KEY",
    "FOREIGN",
    "REFERENCES",
    "DISTINCT",
    "UNION",
    "ALL",
    "ASC",
    "DESC",
    "CASE",
    "WHEN",
    "THEN",
    "ELSE",
    "END",
    "EXISTS",
    "TRUE",
    "FALSE",
    "COUNT",
    "SUM",
    "AVG",
    "MIN",
    "MAX",
];

const SQL_CLAUSE_STARTERS: &[&str] = &[
    "SELECT", "FROM", "WHERE", "GROUP", "ORDER", "HAVING", "LIMIT", "OFFSET", "JOIN", "LEFT",
    "RIGHT", "INNER", "OUTER", "UNION", "INSERT", "UPDATE", "DELETE", "VALUES", "SET",
];

fn sql_format(input: &str) -> Result<String, CodeDiagnostic> {
    let mut out = String::new();
    let mut word = String::new();
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0usize;
    let mut pending_newline = false;
    let mut paren_depth = 0usize;
    let flush_word = |out: &mut String, word: &mut String, pending_newline: &mut bool| {
        if word.is_empty() {
            return;
        }
        let upper = word.to_ascii_uppercase();
        let token = if SQL_KEYWORDS.contains(&upper.as_str()) {
            upper.clone()
        } else {
            word.clone()
        };
        if SQL_CLAUSE_STARTERS.contains(&upper.as_str()) && !out.trim().is_empty() {
            // 从 `SET` 等子句起换行；同一条 SELECT 子句首词同理
            *pending_newline = true;
        }
        if *pending_newline {
            while out.ends_with(' ') || out.ends_with('\n') {
                out.pop();
            }
            if !out.is_empty() {
                out.push('\n');
            }
            *pending_newline = false;
        } else if !out.is_empty()
            && !out.ends_with('\n')
            && !out.ends_with('(')
            && !out.ends_with(' ')
        {
            out.push(' ');
        }
        out.push_str(&token);
        word.clear();
    };
    while i < chars.len() {
        let ch = chars[i];
        // 字符串
        if ch == '\'' || ch == '"' {
            flush_word(&mut out, &mut word, &mut pending_newline);
            let quote = ch;
            let start = i;
            i += 1;
            while i < chars.len() {
                if chars[i] == quote {
                    if chars.get(i + 1) == Some(&quote) {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            let lit: String = chars[start..i].iter().collect();
            if !out.is_empty() && !out.ends_with('\n') && !out.ends_with('(') && !out.ends_with(' ')
            {
                out.push(' ');
            }
            out.push_str(&lit);
            continue;
        }
        // 行注释
        if ch == '-' && chars.get(i + 1) == Some(&'-') {
            flush_word(&mut out, &mut word, &mut pending_newline);
            let start = i;
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            let comment: String = chars[start..i].iter().collect();
            if !out.is_empty() && !out.ends_with('\n') && !out.ends_with(' ') {
                out.push(' ');
            }
            out.push_str(comment.trim_end());
            continue;
        }
        if ch.is_alphanumeric() || ch == '_' {
            word.push(ch);
            i += 1;
            continue;
        }
        flush_word(&mut out, &mut word, &mut pending_newline);
        match ch {
            '(' => {
                paren_depth += 1;
                if !out.is_empty()
                    && !out.ends_with('\n')
                    && !out.ends_with(' ')
                    && !out.ends_with('(')
                {
                    out.push(' ');
                }
                out.push('(');
            }
            ')' => {
                paren_depth = paren_depth.saturating_sub(1);
                while out.ends_with(' ') {
                    out.pop();
                }
                out.push(')');
            }
            ',' => {
                while out.ends_with(' ') {
                    out.pop();
                }
                out.push(',');
                if paren_depth == 0 {
                    out.push('\n');
                }
            }
            ';' => {
                while out.ends_with(' ') {
                    out.pop();
                }
                out.push_str(";\n");
            }
            c if c.is_whitespace() => {}
            other => {
                if !out.is_empty()
                    && !out.ends_with('\n')
                    && !out.ends_with(' ')
                    && !out.ends_with('(')
                {
                    out.push(' ');
                }
                out.push(other);
            }
        }
        i += 1;
    }
    flush_word(&mut out, &mut word, &mut pending_newline);
    let mut out = out.trim().to_string();
    out.push('\n');
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_mapping_and_support_flags() {
        assert_eq!(CodeFormat::from_language("json"), Some(CodeFormat::Json));
        assert_eq!(CodeFormat::from_language("html"), Some(CodeFormat::Xml));
        assert_eq!(CodeFormat::from_language("svg"), Some(CodeFormat::Xml));
        assert_eq!(CodeFormat::from_language("yaml"), Some(CodeFormat::Yaml));
        assert_eq!(CodeFormat::from_language("toml"), Some(CodeFormat::Toml));
        assert_eq!(CodeFormat::from_language("css"), Some(CodeFormat::Css));
        assert_eq!(CodeFormat::from_language("sql"), Some(CodeFormat::Sql));
        assert_eq!(CodeFormat::from_language("text"), None);
        assert_eq!(CodeFormat::from_language("rust"), None);
        assert!(CodeFormat::Json.can_minify());
        assert!(CodeFormat::Xml.can_minify());
        assert!(!CodeFormat::Yaml.can_minify());
        assert!(!CodeFormat::Sql.can_minify());
    }

    #[test]
    fn json_pretty_preserves_key_order_and_numbers() {
        let src = r#"{"b":1,"a":{"x":[true,false,null,1.50,-2e3]},"s":"hi, \"there\""}"#;
        let out = json_format(src, false).unwrap();
        assert_eq!(
            out,
            "{\n  \"b\": 1,\n  \"a\": {\n    \"x\": [\n      true,\n      false,\n      null,\n      1.50,\n      -2e3\n    ]\n  },\n  \"s\": \"hi, \\\"there\\\"\"\n}\n"
        );
        assert!(out.find("\"b\"").unwrap() < out.find("\"a\"").unwrap());
    }

    /// 回归（实机走查）：合法源码经一次格式化后，再次格式化/压缩必须幂等。
    /// 曾经的缺陷是 `toml_split_comment` 的注释返回包含 `#`，而调用方又补了一个 `#`，
    /// 于是每次格式化都多出一个（`# c` → `## c` → `### c`），用户一按就「越按越脏」。
    #[test]
    fn formatting_twice_is_idempotent() {
        let cases = [
            (
                CodeFormat::Json,
                "{\"a\":[1,2],\"b\":{\"c\":\"x, y\"}}",
                "{\n  \"a\": [\n    1,\n    2\n  ],\n  \"b\": {\n    \"c\": \"x, y\"\n  }\n}\n",
            ),
            (
                CodeFormat::Xml,
                "<root><a>hi</a><br/></root>",
                "<root>\n  <a>hi</a>\n  <br/>\n</root>\n",
            ),
            (
                CodeFormat::Yaml,
                "d:\n    e: 1\n    f:\n        - x\n",
                "d:\n  e: 1\n  f:\n    - x\n",
            ),
            (
                CodeFormat::Toml,
                "[pkg]\nname=\"x\"  # c\n[[items]]\nid=1\n",
                "[pkg]\nname = \"x\" # c\n\n[[items]]\nid = 1\n",
            ),
            (
                CodeFormat::Css,
                "body{margin:0;color:red}",
                "body\n{\n  margin: 0;\n  color: red;\n}\n",
            ),
            (
                CodeFormat::Sql,
                "select a,b from t where x=1;",
                "SELECT a,\nb\nFROM t\nWHERE x = 1;\n",
            ),
        ];
        for (format, src, expected) in cases {
            let once = format.format(src).expect("首次格式化必须成功");
            assert_eq!(once, expected, "{format:?} 首次格式化");
            let twice = format.format(&once).expect("二次格式化必须成功");
            assert_eq!(twice, once, "{format:?} 二次格式化必须幂等");
            if format.can_minify() {
                let mini = format.minify(&once).expect("压缩必须成功");
                let mini_twice = format.minify(&mini).expect("二次压缩必须成功");
                assert_eq!(mini_twice, mini, "{format:?} 压缩必须幂等");
            }
        }
    }
    #[test]
    fn json_minify_removes_whitespace_but_keeps_strings_intact() {
        let src = "{\n  \"a\": [ 1, 2 ],\n  \"s\": \" a  b \"\n}";
        assert_eq!(
            json_format(src, true).unwrap(),
            "{\"a\":[1,2],\"s\":\" a  b \"}\n"
        );
    }

    #[test]
    fn json_error_reports_line_and_column() {
        let err = json_format("{\n  \"a\": 1,\n  \"b\": \n}", false).unwrap_err();
        assert_eq!(err.line, 4);
        assert!(err.message.contains("非法值"), "{}", err.message);

        let err = json_format("{\"a\": 1", false).unwrap_err();
        assert!(
            err.message.contains("逗号") || err.message.contains("}"),
            "{}",
            err.message
        );

        let err = json_format("[1, 2, ]", false).unwrap_err();
        assert_eq!(err.line, 1);
    }

    #[test]
    fn xml_pretty_and_minify() {
        let src = "<root><a x=\"1\">hello</a><br/><!-- c --></root>";
        let pretty = xml_format(src, false).unwrap();
        assert_eq!(
            pretty,
            "<root>\n  <a x=\"1\">hello</a>\n  <br/>\n  <!-- c -->\n</root>\n"
        );
        let mini = xml_format("<root>\n  <a> hi </a>\n</root>", true).unwrap();
        assert_eq!(mini, "<root><a>hi</a></root>\n");
    }

    #[test]
    fn xml_reports_mismatched_and_unclosed_tags() {
        let err = xml_format("<a>\n  <b>\n</a>", false).unwrap_err();
        assert_eq!(err.line, 3);
        assert!(err.message.contains("不匹配"), "{}", err.message);

        let err = xml_format("<a><b></b>", false).unwrap_err();
        assert!(err.message.contains("未闭合"), "{}", err.message);

        let err = xml_format("<a></c>", false).unwrap_err();
        assert!(err.message.contains("不匹配") || err.message.contains("多余"));
    }

    #[test]
    fn xml_html_void_tags_do_not_need_closing() {
        let src = "<div><img src=\"a.png\"><br><p>ok</p></div>";
        let out = xml_format(src, false).unwrap();
        assert!(out.contains("<img src=\"a.png\">"));
        assert!(out.contains("<br>"));
    }

    #[test]
    fn yaml_reindents_to_two_spaces_and_rejects_tabs() {
        let src = "a:\n    b: 1\n    c:\n        - x\n        - y\nd: 2\n";
        let out = yaml_format(src).unwrap();
        assert_eq!(out, "a:\n  b: 1\n  c:\n    - x\n    - y\nd: 2\n");
        let err = yaml_format("a:\n\tb: 1\n").unwrap_err();
        assert_eq!(err.line, 2);
    }

    #[test]
    fn toml_normalizes_kv_and_sections() {
        let src = "[pkg]\nname=\"x\"  # c\nversion   =  '1.0'\n\n[[items]]\nid=1\n";
        let out = toml_format(src).unwrap();
        assert!(out.contains("name = \"x\" # c"), "{out}");
        assert!(out.contains("[pkg]\nname = \"x\""), "{out}");
        assert!(out.contains("version = '1.0'"), "{out}");
        assert!(out.contains("[[items]]\nid = 1"), "{out}");
    }

    #[test]
    fn css_indents_rules_and_reports_errors() {
        let src = "body{margin:0;color:red}a, b > c { padding : 2px ; }";
        let out = css_format(src).unwrap();
        assert_eq!(
            out,
            "body\n{\n  margin: 0;\n  color: red;\n}\na, b > c\n{\n  padding: 2px;\n}\n"
        );
        assert!(css_format("a { color: red").is_err());
        assert!(css_format("}").is_err());
        assert!(css_format("a { /* x").is_err());
    }

    #[test]
    fn sql_formats_major_clauses_and_preserves_strings() {
        let out =
            sql_format("select id,name from users where name='select from' order by id desc;")
                .unwrap();
        assert_eq!(
            out,
            "SELECT id,\nname\nFROM users\nWHERE name = 'select from'\nORDER BY id DESC;\n"
        );
    }

    #[test]
    fn minify_is_rejected_for_non_json_xml_formats() {
        let err = CodeFormat::Yaml.minify("a: 1").unwrap_err();
        assert!(err.message.contains("不支持"));
    }
}
