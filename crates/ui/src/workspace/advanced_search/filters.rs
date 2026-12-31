//! 高级搜索的纯条件校验、匹配与摘要。
//!
//! 本模块只做内存计算：校验输入草稿、生成可复用的条件、对已返回对象做匹配。
//! 不做网络或磁盘访问，不依赖界面状态。

use chrono::{Local, NaiveDate, TimeZone};
use object_storage_domain::CloudObject;

/// 搜索范围。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Scope {
    /// 当前目录这一层，不含子目录。
    Current,
    /// 当前目录及其所有子目录。
    Recursive,
    /// 整个当前桶。
    Bucket,
}

/// 文件名匹配方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NameMatch {
    Contains,
    Equals,
    StartsWith,
    Wildcard,
}

/// 单个对象的匹配结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Match {
    /// 满足全部已启用条件。
    Yes,
    /// 明确不满足某个条件。
    No,
    /// 其他条件全部满足，但缺少可用的修改时间。
    Unknown,
}

/// 待校验的筛选输入（借用调用方文本，不保留引用到条件中）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Draft<'a> {
    pub(super) scope: Scope,
    pub(super) directory: Option<&'a str>,
    pub(super) prefix: &'a str,
    pub(super) name: &'a str,
    pub(super) name_mode: NameMatch,
    pub(super) case_sensitive: bool,
    pub(super) extensions: &'a str,
    pub(super) min_bytes: &'a str,
    pub(super) max_bytes: &'a str,
    pub(super) size_unit: u64,
    pub(super) from: &'a str,
    pub(super) through: &'a str,
}

/// 校验后的条件集合。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Conditions {
    pub(super) scope: Scope,
    /// 已包含目录的字面前缀；空串表示为 `None`。整桶范围忽略目录。
    pub(super) prefix: Option<String>,
    name: Option<NameCondition>,
    extensions: Vec<ExtensionFilter>,
    min_bytes: Option<u64>,
    max_bytes: Option<u64>,
    from_date: Option<NaiveDate>,
    from_millis: Option<i64>,
    through_date: Option<NaiveDate>,
    /// 结束日期的下一自然日零点（本地时区），排除上界。
    through_end_millis: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct NameCondition {
    raw: String,
    mode: NameMatch,
    case_sensitive: bool,
    pattern: NamePattern,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum NamePattern {
    Contains(String),
    Equals(String),
    StartsWith(String),
    Wildcard(Vec<char>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ExtensionFilter {
    Named(String),
    NoExtension,
}

impl<'a> Draft<'a> {
    /// 校验所有输入；任何字段无效立即返回中文错误，不产生可执行条件。
    pub(super) fn validate(self) -> Result<Conditions, String> {
        let Draft {
            scope,
            directory,
            prefix,
            name,
            name_mode,
            case_sensitive,
            extensions,
            min_bytes,
            max_bytes,
            size_unit,
            from,
            through,
        } = self;

        let relative_prefix = prefix;
        if scope == Scope::Current && relative_prefix.contains('/') {
            return Err(format!(
                "当前层范围的路径前缀不能包含目录分隔符“/”：「{relative_prefix}」；请改选递归范围或去掉斜杠"
            ));
        }
        let has_prefix_condition = !relative_prefix.is_empty();

        let mut effective_prefix = String::new();
        if scope != Scope::Bucket
            && let Some(directory) = directory
        {
            effective_prefix.push_str(directory);
        }
        effective_prefix.push_str(relative_prefix);
        let prefix = if effective_prefix.is_empty() {
            None
        } else {
            Some(effective_prefix)
        };

        let name = if name.is_empty() {
            None
        } else {
            if name.contains('/') {
                return Err(format!(
                    "文件名条件不能包含目录分隔符“/”：「{name}」；文件名只匹配最后一个斜杠后的部分"
                ));
            }
            let normalized = if case_sensitive {
                name.to_string()
            } else {
                name.to_lowercase()
            };
            let pattern = match name_mode {
                NameMatch::Contains => NamePattern::Contains(normalized),
                NameMatch::Equals => NamePattern::Equals(normalized),
                NameMatch::StartsWith => NamePattern::StartsWith(normalized),
                NameMatch::Wildcard => NamePattern::Wildcard(normalized.chars().collect()),
            };
            Some(NameCondition {
                raw: name.to_string(),
                mode: name_mode,
                case_sensitive,
                pattern,
            })
        };

        let extensions = parse_extensions(extensions)?;

        let min_bytes = parse_size_bound(min_bytes, size_unit, "最小大小")?;
        let max_bytes = parse_size_bound(max_bytes, size_unit, "最大大小")?;
        if let (Some(min), Some(max)) = (min_bytes, max_bytes)
            && min > max
        {
            return Err(format!("最小大小不能大于最大大小：{min} 字节 > {max} 字节"));
        }

        let from_date = parse_date(from, "开始日期")?;
        let through_date = parse_date(through, "结束日期")?;
        if let (Some(from_date), Some(through_date)) = (from_date, through_date)
            && from_date > through_date
        {
            return Err(format!(
                "开始日期不能晚于结束日期：{} > {}",
                format_date(from_date),
                format_date(through_date)
            ));
        }

        let from_millis = match from_date {
            Some(date) => Some(local_day_start_millis(date)?),
            None => None,
        };
        let through_end_millis = match through_date {
            Some(date) => {
                let next_day = date
                    .succ_opt()
                    .ok_or_else(|| format!("结束日期超出可表示范围：{}", format_date(date)))?;
                Some(local_day_start_millis(next_day)?)
            }
            None => None,
        };

        let has_condition = has_prefix_condition
            || name.is_some()
            || !extensions.is_empty()
            || min_bytes.is_some()
            || max_bytes.is_some()
            || from_date.is_some()
            || through_date.is_some();
        if !has_condition {
            return Err(
                "请至少设置一个筛选条件：可填写路径前缀、文件名、扩展名、大小或修改日期"
                    .to_string(),
            );
        }

        Ok(Conditions {
            scope,
            prefix,
            name,
            extensions,
            min_bytes,
            max_bytes,
            from_date,
            from_millis,
            through_date,
            through_end_millis,
        })
    }
}

impl Conditions {
    /// 判断对象是否满足条件。缺少修改时间（时间戳为 0）且仅日期条件无法判断时返回 `Unknown`。
    pub(super) fn matches(&self, object: &CloudObject) -> Match {
        // 搜索只列普通文件，目录占位键（以 `/` 结尾）不参与匹配。
        if object.key.is_empty() || object.key.ends_with('/') {
            return Match::No;
        }

        let remainder = match &self.prefix {
            Some(prefix) => match object.key.strip_prefix(prefix.as_str()) {
                Some(remainder) => remainder,
                None => return Match::No,
            },
            None => object.key.as_str(),
        };
        if self.scope == Scope::Current && remainder.contains('/') {
            return Match::No;
        }

        let file_name = match object.key.rsplit_once('/') {
            Some((_, name)) => name,
            None => object.key.as_str(),
        };

        if let Some(name) = &self.name
            && !name.matches(file_name)
        {
            return Match::No;
        }

        if !self.extensions.is_empty() {
            let extension = file_extension(file_name);
            let extension_lower = extension.map(|ext| ext.to_lowercase());
            let matched = self.extensions.iter().any(|filter| match filter {
                ExtensionFilter::NoExtension => extension.is_none(),
                ExtensionFilter::Named(expected) => {
                    extension_lower.as_deref() == Some(expected.as_str())
                }
            });
            if !matched {
                return Match::No;
            }
        }

        if let Some(min) = self.min_bytes
            && object.size < min
        {
            return Match::No;
        }
        if let Some(max) = self.max_bytes
            && object.size > max
        {
            return Match::No;
        }

        if self.from_date.is_none() && self.through_date.is_none() {
            return Match::Yes;
        }
        if object.put_time_millis == 0 {
            return Match::Unknown;
        }
        if let Some(from) = self.from_millis
            && object.put_time_millis < from
        {
            return Match::No;
        }
        if let Some(end_exclusive) = self.through_end_millis
            && object.put_time_millis >= end_exclusive
        {
            return Match::No;
        }
        Match::Yes
    }

    /// 生成中文摘要，只列出真正生效的条件。
    pub(super) fn summary(&self) -> String {
        let mut parts = Vec::new();
        parts.push(format!("范围：{}", scope_label(self.scope)));
        if let Some(prefix) = &self.prefix {
            parts.push(format!("前缀「{prefix}」"));
        }
        if let Some(name) = &self.name {
            let mode = match name.mode {
                NameMatch::Contains => "包含",
                NameMatch::Equals => "等于",
                NameMatch::StartsWith => "开头是",
                NameMatch::Wildcard => "通配符匹配",
            };
            let case = if name.case_sensitive {
                "区分大小写"
            } else {
                "忽略大小写"
            };
            parts.push(format!("文件名{mode}「{}」（{case}）", name.raw));
        }
        if !self.extensions.is_empty() {
            let list = self
                .extensions
                .iter()
                .map(|filter| match filter {
                    ExtensionFilter::Named(name) => name.clone(),
                    ExtensionFilter::NoExtension => "无扩展名".to_string(),
                })
                .collect::<Vec<_>>()
                .join("、");
            parts.push(format!("扩展名：{list}"));
        }
        match (self.min_bytes, self.max_bytes) {
            (Some(min), Some(max)) => parts.push(format!("大小：{min} 至 {max} 字节")),
            (Some(min), None) => parts.push(format!("大小不小于 {min} 字节")),
            (None, Some(max)) => parts.push(format!("大小不大于 {max} 字节")),
            (None, None) => {}
        }
        match (self.from_date, self.through_date) {
            (Some(from), Some(through)) => parts.push(format!(
                "修改日期：{} 至 {}（本地时区）",
                format_date(from),
                format_date(through)
            )),
            (Some(from), None) => parts.push(format!(
                "修改日期：不早于 {}（本地时区）",
                format_date(from)
            )),
            (None, Some(through)) => parts.push(format!(
                "修改日期：不晚于 {}（本地时区）",
                format_date(through)
            )),
            (None, None) => {}
        }
        parts.join("；")
    }
}

impl NameCondition {
    fn matches(&self, file_name: &str) -> bool {
        let lowered;
        let candidate: &str = if self.case_sensitive {
            file_name
        } else {
            lowered = file_name.to_lowercase();
            lowered.as_str()
        };
        match &self.pattern {
            NamePattern::Contains(pattern) => candidate.contains(pattern),
            NamePattern::Equals(pattern) => candidate == pattern,
            NamePattern::StartsWith(pattern) => candidate.starts_with(pattern),
            NamePattern::Wildcard(pattern) => {
                let text: Vec<char> = candidate.chars().collect();
                wildcard_match(pattern, &text)
            }
        }
    }
}

fn scope_label(scope: Scope) -> &'static str {
    match scope {
        Scope::Current => "当前目录这一层",
        Scope::Recursive => "当前目录及其子目录",
        Scope::Bucket => "整个当前桶",
    }
}

fn parse_extensions(input: &str) -> Result<Vec<ExtensionFilter>, String> {
    let mut result = Vec::new();
    for raw in input.split([',', '，']) {
        let token = raw.trim();
        if token.is_empty() {
            continue;
        }
        if token == "无扩展名" {
            if !result.contains(&ExtensionFilter::NoExtension) {
                result.push(ExtensionFilter::NoExtension);
            }
            continue;
        }
        let without_leading_dot = token.strip_prefix('.').unwrap_or(token);
        let extension = match without_leading_dot.rsplit_once('.') {
            Some((_, tail)) => tail,
            None => without_leading_dot,
        };
        if extension.is_empty() {
            return Err(format!(
                "扩展名「{token}」的点后部分为空；无扩展名请填写“无扩展名”"
            ));
        }
        if extension.contains('/') {
            return Err(format!("扩展名不能包含目录分隔符“/”：「{token}」"));
        }
        let normalized = extension.to_lowercase();
        let filter = ExtensionFilter::Named(normalized);
        if !result.contains(&filter) {
            result.push(filter);
        }
    }
    Ok(result)
}

fn parse_size_bound(raw: &str, unit: u64, label: &str) -> Result<Option<u64>, String> {
    let text = raw.trim();
    if text.is_empty() {
        return Ok(None);
    }
    if !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(format!("{label}必须是非负整数：「{raw}」"));
    }
    if unit == 0 {
        return Err(format!("{label}无法换算：大小单位必须大于 0"));
    }
    let value: u64 = text
        .parse()
        .map_err(|_| format!("{label}数值超出范围：「{raw}」"))?;
    value
        .checked_mul(unit)
        .map(Some)
        .ok_or_else(|| format!("{label}乘以大小单位后溢出：「{raw}」"))
}

fn parse_date(raw: &str, label: &str) -> Result<Option<NaiveDate>, String> {
    let text = raw.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let bytes = text.as_bytes();
    let shape_ok = bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[..4].iter().all(|byte| byte.is_ascii_digit())
        && bytes[5..7].iter().all(|byte| byte.is_ascii_digit())
        && bytes[8..].iter().all(|byte| byte.is_ascii_digit());
    if !shape_ok {
        return Err(format!("{label}格式无效：「{raw}」，应为 YYYY-MM-DD"));
    }
    NaiveDate::parse_from_str(text, "%Y-%m-%d")
        .map(Some)
        .map_err(|_| format!("{label}不存在：「{raw}」，请核对年月日"))
}

fn format_date(date: NaiveDate) -> String {
    date.format("%Y-%m-%d").to_string()
}

/// 本地时区某自然日的起点（毫秒）。遇到夏令时跳过零点时，取当天最早的本地时刻。
fn local_day_start_millis(date: NaiveDate) -> Result<i64, String> {
    for hour in 0..24 {
        let Some(naive) = date.and_hms_opt(hour, 0, 0) else {
            continue;
        };
        if let Some(datetime) = Local.from_local_datetime(&naive).earliest() {
            return Ok(datetime.timestamp_millis());
        }
    }
    Err(format!("无法确定本地时区的日期起点：{}", format_date(date)))
}

/// 逐字符通配符匹配：仅 `*`（任意多个字符）与 `?`（单个字符）有特殊含义。
/// 使用单星号回溯位置，最坏时间为多项式级，不会指数级回溯。
fn wildcard_match(pattern: &[char], text: &[char]) -> bool {
    let mut pattern_index = 0;
    let mut text_index = 0;
    let mut star_index = None;
    let mut star_match_start = 0;

    while text_index < text.len() {
        if pattern_index < pattern.len()
            && (pattern[pattern_index] == '?' || pattern[pattern_index] == text[text_index])
        {
            pattern_index += 1;
            text_index += 1;
        } else if pattern_index < pattern.len() && pattern[pattern_index] == '*' {
            star_index = Some(pattern_index);
            star_match_start = text_index;
            pattern_index += 1;
        } else if let Some(star) = star_index {
            pattern_index = star + 1;
            star_match_start += 1;
            text_index = star_match_start;
        } else {
            return false;
        }
    }

    while pattern_index < pattern.len() && pattern[pattern_index] == '*' {
        pattern_index += 1;
    }
    pattern_index == pattern.len()
}

/// 文件名最后一个点后的非空部分；点后为空则视为无扩展名。
fn file_extension(file_name: &str) -> Option<&str> {
    let (_, tail) = file_name.rsplit_once('.')?;
    if tail.is_empty() { None } else { Some(tail) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn base_draft<'a>(scope: Scope, directory: Option<&'a str>, prefix: &'a str) -> Draft<'a> {
        Draft {
            scope,
            directory,
            prefix,
            name: "",
            name_mode: NameMatch::Contains,
            case_sensitive: false,
            extensions: "",
            min_bytes: "",
            max_bytes: "",
            size_unit: 1,
            from: "",
            through: "",
        }
    }

    fn object(key: &str, size: u64, modified_millis: i64) -> CloudObject {
        CloudObject {
            key: key.to_string(),
            size,
            mime_type: None,
            etag: None,
            put_time_millis: modified_millis,
        }
    }

    fn local_millis(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> i64 {
        Local
            .with_ymd_and_hms(year, month, day, hour, minute, 0)
            .earliest()
            .expect("本地时间应存在")
            .timestamp_millis()
    }

    #[test]
    fn relative_prefix_uses_directory_literally_and_scope_limits() {
        let current = Draft {
            directory: Some("docs/"),
            prefix: "im",
            ..base_draft(Scope::Current, None, "")
        }
        .validate()
        .expect("当前层相对前缀应有效");
        assert_eq!(current.scope, Scope::Current);
        assert_eq!(current.prefix.as_deref(), Some("docs/im"));
        assert_eq!(current.matches(&object("docs/image.png", 1, 0)), Match::Yes);
        assert_eq!(current.matches(&object("docs/img/a.png", 1, 0)), Match::No);
        assert_eq!(current.matches(&object("docs/other.png", 1, 0)), Match::No);

        let recursive = Draft {
            directory: Some("docs/"),
            prefix: "img/",
            ..base_draft(Scope::Recursive, None, "")
        }
        .validate()
        .expect("递归范围应允许斜杠前缀");
        assert_eq!(recursive.prefix.as_deref(), Some("docs/img/"));
        assert_eq!(
            recursive.matches(&object("docs/img/a.png", 1, 0)),
            Match::Yes
        );
        assert_eq!(
            recursive.matches(&object("other/img/a.png", 1, 0)),
            Match::No
        );

        let no_added_slash = Draft {
            directory: Some("docs/"),
            prefix: "",
            name: "file",
            ..base_draft(Scope::Recursive, None, "")
        }
        .validate()
        .expect("目录前缀应保留");
        assert_eq!(no_added_slash.prefix.as_deref(), Some("docs/"));
        assert_eq!(
            no_added_slash.matches(&object("docs/file.png", 1, 0)),
            Match::Yes
        );
        assert_eq!(
            no_added_slash.matches(&object("other/file.png", 1, 0)),
            Match::No
        );

        let literal_without_slash = Draft {
            directory: Some("docs"),
            prefix: "",
            name: "file",
            ..base_draft(Scope::Recursive, None, "")
        }
        .validate()
        .expect("不补斜杠的字面前缀应保留");
        assert_eq!(literal_without_slash.prefix.as_deref(), Some("docs"));
        assert_eq!(
            literal_without_slash.matches(&object("docs2/file.png", 1, 0)),
            Match::Yes
        );

        let bucket = Draft {
            directory: Some("docs/"),
            prefix: "img/",
            ..base_draft(Scope::Bucket, None, "")
        }
        .validate()
        .expect("整桶范围应忽略目录");
        assert_eq!(bucket.prefix.as_deref(), Some("img/"));
        assert_eq!(bucket.matches(&object("img/a.png", 1, 0)), Match::Yes);
        assert_eq!(bucket.matches(&object("docs/img/a.png", 1, 0)), Match::No);

        let case_sensitive = Draft {
            directory: Some("Docs/"),
            prefix: "im",
            case_sensitive: true,
            ..base_draft(Scope::Recursive, None, "")
        }
        .validate()
        .expect("前缀区分大小写");
        assert_eq!(
            case_sensitive.matches(&object("docs/image.png", 1, 0)),
            Match::No
        );
        assert_eq!(
            case_sensitive.matches(&object("Docs/image.png", 1, 0)),
            Match::Yes
        );

        let slash_error = Draft {
            prefix: "img/",
            ..base_draft(Scope::Current, Some("docs/"), "")
        }
        .validate()
        .expect_err("当前层前缀不允许斜杠");
        assert!(slash_error.contains("当前层") && slash_error.contains('/'));
    }

    #[test]
    fn name_conditions_match_basename_case_and_unicode_wildcards() {
        let contains = Draft {
            name: "LOGO",
            name_mode: NameMatch::Contains,
            ..base_draft(Scope::Bucket, None, "")
        }
        .validate()
        .expect("包含条件应有效");
        assert_eq!(contains.matches(&object("dir/logo.png", 1, 0)), Match::Yes);
        assert_eq!(contains.matches(&object("dir/other.png", 1, 0)), Match::No);

        let equals_case_sensitive = Draft {
            name: "logo.png",
            name_mode: NameMatch::Equals,
            case_sensitive: true,
            ..base_draft(Scope::Bucket, None, "")
        }
        .validate()
        .expect("等于条件应有效");
        assert_eq!(
            equals_case_sensitive.matches(&object("dir/logo.png", 1, 0)),
            Match::Yes
        );
        assert_eq!(
            equals_case_sensitive.matches(&object("dir/Logo.png", 1, 0)),
            Match::No
        );

        let wildcard = Draft {
            name: "猫?.png",
            name_mode: NameMatch::Wildcard,
            case_sensitive: true,
            ..base_draft(Scope::Bucket, None, "")
        }
        .validate()
        .expect("通配符条件应有效");
        assert_eq!(wildcard.matches(&object("dir/猫1.png", 1, 0)), Match::Yes);
        assert_eq!(wildcard.matches(&object("dir/猫图.png", 1, 0)), Match::Yes);
        assert_eq!(wildcard.matches(&object("dir/猫12.png", 1, 0)), Match::No);
        assert_eq!(wildcard.matches(&object("dir/猫.png", 1, 0)), Match::No);

        let star = Draft {
            name: "*猫?*",
            name_mode: NameMatch::Wildcard,
            case_sensitive: true,
            ..base_draft(Scope::Bucket, None, "")
        }
        .validate()
        .expect("多星号通配符应有效");
        assert_eq!(star.matches(&object("dir/大猫小图", 1, 0)), Match::Yes);
        assert_eq!(star.matches(&object("dir/大猫", 1, 0)), Match::No);

        let insensitive_wildcard = Draft {
            name: "L?GO.PNG",
            name_mode: NameMatch::Wildcard,
            ..base_draft(Scope::Bucket, None, "")
        }
        .validate()
        .expect("忽略大小写通配符应有效");
        assert_eq!(
            insensitive_wildcard.matches(&object("dir/logo.png", 1, 0)),
            Match::Yes
        );

        let long_pattern = "*a*a*a*a*a*a*a*a*a*a*b";
        let long_name = "a".repeat(48);
        let no_match = Draft {
            name: long_pattern,
            name_mode: NameMatch::Wildcard,
            case_sensitive: true,
            ..base_draft(Scope::Bucket, None, "")
        }
        .validate()
        .expect("长通配符应有效");
        assert_eq!(no_match.matches(&object(&long_name, 1, 0)), Match::No);

        let slash_name = Draft {
            name: "a/b",
            name_mode: NameMatch::Contains,
            ..base_draft(Scope::Bucket, None, "")
        }
        .validate()
        .expect_err("文件名条件不能含斜杠");
        assert!(slash_name.contains("文件名") && slash_name.contains('/'));
    }

    #[test]
    fn unknown_modified_time_is_only_unknown_when_other_conditions_pass() {
        let with_date = Draft {
            name: "report",
            from: "2026-12-01",
            through: "2026-12-31",
            ..base_draft(Scope::Bucket, None, "")
        }
        .validate()
        .expect("日期条件应有效");
        assert_eq!(
            with_date.matches(&object("a/report.txt", 5, 0)),
            Match::Unknown
        );
        assert_eq!(with_date.matches(&object("a/other.txt", 5, 0)), Match::No);

        let inside = local_millis(2026, 12, 15, 12, 0);
        assert_eq!(
            with_date.matches(&object("a/report.txt", 5, inside)),
            Match::Yes
        );
        let before = local_millis(2026, 11, 30, 23, 59);
        assert_eq!(
            with_date.matches(&object("a/report.txt", 5, before)),
            Match::No
        );

        let without_date = Draft {
            name: "report",
            ..base_draft(Scope::Bucket, None, "")
        }
        .validate()
        .expect("无日期条件应有效");
        assert_eq!(
            without_date.matches(&object("a/report.txt", 5, 0)),
            Match::Yes
        );

        let size_fails = Draft {
            min_bytes: "10",
            from: "2026-12-01",
            ..base_draft(Scope::Bucket, None, "")
        }
        .validate()
        .expect("大小与日期条件应有效");
        assert_eq!(size_fails.matches(&object("a/report.txt", 5, 0)), Match::No);
    }

    #[test]
    fn size_validation_rejects_overflow_reversal_and_bounds_are_inclusive() {
        let overflow = Draft {
            min_bytes: "18446744073709551615",
            size_unit: 1024,
            ..base_draft(Scope::Bucket, None, "")
        }
        .validate()
        .expect_err("乘法溢出应报错");
        assert!(overflow.contains("溢出"));

        let too_large_number = Draft {
            min_bytes: "18446744073709551616",
            size_unit: 1,
            ..base_draft(Scope::Bucket, None, "")
        }
        .validate()
        .expect_err("数值超出 u64 应报错");
        assert!(too_large_number.contains("超出范围"));

        let reversed = Draft {
            min_bytes: "2",
            max_bytes: "1",
            size_unit: 1024,
            ..base_draft(Scope::Bucket, None, "")
        }
        .validate()
        .expect_err("区间倒序应报错");
        assert!(reversed.contains("最小大小"));

        let negative = Draft {
            min_bytes: "-1",
            ..base_draft(Scope::Bucket, None, "")
        }
        .validate()
        .expect_err("负数应报错");
        assert!(negative.contains("非负整数"));

        let conditions = Draft {
            min_bytes: "1",
            max_bytes: "2",
            size_unit: 1024,
            ..base_draft(Scope::Bucket, None, "")
        }
        .validate()
        .expect("大小区间应有效");
        assert_eq!(conditions.matches(&object("a", 1024, 0)), Match::Yes);
        assert_eq!(conditions.matches(&object("a", 2048, 0)), Match::Yes);
        assert_eq!(conditions.matches(&object("a", 1023, 0)), Match::No);
        assert_eq!(conditions.matches(&object("a", 2049, 0)), Match::No);

        let zero = Draft {
            min_bytes: "0",
            max_bytes: "0",
            ..base_draft(Scope::Bucket, None, "")
        }
        .validate()
        .expect("零字节边界应有效");
        assert_eq!(zero.matches(&object("a", 0, 0)), Match::Yes);
        assert_eq!(zero.matches(&object("a", 1, 0)), Match::No);
    }

    #[test]
    fn date_range_uses_local_midnight_and_crosses_day_boundaries() {
        let end_of_2026 = Draft {
            through: "2026-12-31",
            ..base_draft(Scope::Bucket, None, "")
        }
        .validate()
        .expect("结束日期应有效");
        let next_year_start = local_millis(2027, 1, 1, 0, 0);
        assert_eq!(
            end_of_2026.matches(&object("a", 1, next_year_start - 1)),
            Match::Yes
        );
        assert_eq!(
            end_of_2026.matches(&object("a", 1, next_year_start)),
            Match::No
        );

        let start_of_2026 = Draft {
            from: "2026-12-31",
            ..base_draft(Scope::Bucket, None, "")
        }
        .validate()
        .expect("开始日期应有效");
        let day_start = local_millis(2026, 12, 31, 0, 0);
        assert_eq!(
            start_of_2026.matches(&object("a", 1, day_start)),
            Match::Yes
        );
        assert_eq!(
            start_of_2026.matches(&object("a", 1, day_start - 1)),
            Match::No
        );

        let range = Draft {
            from: "2026-12-31",
            through: "2027-01-01",
            ..base_draft(Scope::Bucket, None, "")
        }
        .validate()
        .expect("跨年区间应有效");
        let range_end = local_millis(2027, 1, 2, 0, 0);
        assert_eq!(range.matches(&object("a", 1, range_end - 1)), Match::Yes);
        assert_eq!(range.matches(&object("a", 1, range_end)), Match::No);

        let reversed = Draft {
            from: "2027-01-02",
            through: "2027-01-01",
            ..base_draft(Scope::Bucket, None, "")
        }
        .validate()
        .expect_err("日期逆序应报错");
        assert!(reversed.contains("晚于"));

        let malformed = Draft {
            from: "2026-2-3",
            ..base_draft(Scope::Bucket, None, "")
        }
        .validate()
        .expect_err("日期格式错误应报错");
        assert!(malformed.contains("YYYY-MM-DD"));

        let missing_day = Draft {
            through: "2026-02-30",
            ..base_draft(Scope::Bucket, None, "")
        }
        .validate()
        .expect_err("不存在的日期应报错");
        assert!(missing_day.contains("不存在"));
    }

    #[test]
    fn extensions_are_normalized_deduplicated_and_grouped_as_or() {
        let conditions = Draft {
            extensions: "PNG, 无扩展名, .jpg，.png",
            ..base_draft(Scope::Bucket, None, "")
        }
        .validate()
        .expect("扩展名条件应有效");
        assert_eq!(
            conditions.matches(&object("docs/cover.PnG", 1, 0)),
            Match::Yes
        );
        assert_eq!(
            conditions.matches(&object("docs/photo.JPG", 1, 0)),
            Match::Yes
        );
        assert_eq!(conditions.matches(&object("docs/README", 1, 0)), Match::Yes);
        assert_eq!(conditions.matches(&object("docs/note.", 1, 0)), Match::Yes);
        assert_eq!(
            conditions.matches(&object("docs/note.txt", 1, 0)),
            Match::No
        );
        assert_eq!(
            conditions.matches(&object("docs/archive.tar.png", 1, 0)),
            Match::Yes
        );

        assert_eq!(
            conditions.extensions,
            vec![
                ExtensionFilter::Named("png".to_string()),
                ExtensionFilter::NoExtension,
                ExtensionFilter::Named("jpg".to_string()),
            ]
        );

        let empty_dot = Draft {
            extensions: ".",
            ..base_draft(Scope::Bucket, None, "")
        }
        .validate()
        .expect_err("点后为空应报错");
        assert!(empty_dot.contains("无扩展名"));
    }

    #[test]
    fn no_condition_is_rejected_and_summary_lists_active_conditions() {
        let empty = base_draft(Scope::Current, Some("docs/"), "")
            .validate()
            .expect_err("无筛选条件不能提交");
        assert!(empty.contains("至少设置一个筛选条件"));

        let conditions = Draft {
            scope: Scope::Recursive,
            directory: Some("docs/"),
            prefix: "img",
            name: "logo",
            name_mode: NameMatch::StartsWith,
            case_sensitive: true,
            extensions: "PNG, 无扩展名",
            min_bytes: "1",
            max_bytes: "2",
            size_unit: 1024,
            from: "2026-12-01",
            through: "2026-12-29",
        }
        .validate()
        .expect("组合条件应有效");
        let summary = conditions.summary();
        assert!(summary.contains("范围：当前目录及其子目录"), "{summary}");
        assert!(summary.contains("前缀「docs/img」"), "{summary}");
        assert!(
            summary.contains("文件名开头是「logo」（区分大小写）"),
            "{summary}"
        );
        assert!(summary.contains("扩展名：png、无扩展名"), "{summary}");
        assert!(summary.contains("大小：1024 至 2048 字节"), "{summary}");
        assert!(
            summary.contains("修改日期：2026-12-01 至 2026-12-29（本地时区）"),
            "{summary}"
        );

        let only_name = Draft {
            name: "logo",
            ..base_draft(Scope::Bucket, None, "")
        }
        .validate()
        .expect("仅文件名条件应有效");
        let summary = only_name.summary();
        assert!(summary.contains("范围：整个当前桶"), "{summary}");
        assert!(summary.contains("文件名包含「logo」"), "{summary}");
        assert!(!summary.contains("扩展名"), "{summary}");
        assert!(
            !summary.contains("大小：") && !summary.contains("大小不"),
            "{summary}"
        );
        assert!(!summary.contains("修改日期"), "{summary}");
    }
}
