//! 本模块的单元测试（拆分自原 workspace_view.rs 的 `mod tests`）。
//!
//! 纯逻辑（选择语义、排序/过滤、路径与校验、格式化）在这里锁死；
//! 键盘交互可用无窗口测试覆盖，视觉和原生手势仍需实机验收。

use super::copy_move::*;
use super::delete::*;
use super::download::*;
use super::folder::*;
use super::menus::*;
use super::sidebar::*;
use super::titlebar::*;
use super::upload::*;
use super::*;
// `IconName::path()` 来自 gpui-component 的 `IconNamed`（crate 根 `pub use icon::*`）
use gpui_component::IconNamed as _;
use object_storage_persistence::MAX_UPLOAD_SIZE_MB_CEILING;

/// 回归测试：外观订阅必须被**视图持有**，不能是调用点里的局部变量。
///
/// gpui 的 `Subscription` 析构即退订，所以只要 `watch_window_appearance`
/// 忘了把返回值存进 `appearance_subscription`（或有人把订阅挪回窗口创建闭包
/// 里当局部变量），系统切换亮/暗就再也不会通知本 App——主题只在启动和保存
/// 设置时更新过。这个 bug 曾经真实存在。
#[gpui::test]
fn watch_window_appearance_is_retained_by_the_view(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        crate::init(cx);
    });

    let db = std::env::temp_dir().join(format!(
        "cloudstorage-appearance-{}-{}.sqlite",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let services = Arc::new(AppServices::open_at(&db).expect("打开临时库"));

    let (view, cx) = cx.add_window_view(move |window, cx| {
        let mut view = WorkspaceView::for_test(services, cx);
        view.watch_window_appearance(window);
        view
    });

    assert!(
        view.read_with(cx, |view, _| view.appearance_subscription.is_some()),
        "外观订阅没有被视图持有：系统切换亮/暗将不再生效"
    );

    std::fs::remove_file(&db).ok();
}

#[test]
fn format_size_human_readable() {
    assert_eq!(format_size(0), "0 B");
    assert_eq!(format_size(1023), "1023 B");
    assert_eq!(format_size(1024), "1.0 KB");
    assert_eq!(format_size(1536), "1.5 KB");
    assert_eq!(format_size(1024 * 1024), "1.0 MB");
    assert_eq!(format_size(5 * 1024 * 1024 * 1024), "5.0 GB");
    // 超出 TB 封顶：不再升单位
    let tb = 1024.0_f64.powi(4);
    assert_eq!(format_size((tb * 2048.0) as u64), "2048.0 TB");
}

#[test]
fn format_integer_grouped_adds_commas() {
    assert_eq!(format_integer_grouped(0), "0");
    assert_eq!(format_integer_grouped(999), "999");
    assert_eq!(format_integer_grouped(36_648), "36,648");
    assert_eq!(format_integer_grouped(1_234_567), "1,234,567");
}

#[test]
fn display_name_takes_last_segment() {
    assert_eq!(display_name("a/b/c.txt"), "c.txt");
    assert_eq!(display_name("c.txt"), "c.txt");
    assert_eq!(display_name("a/b/"), "b");
    assert_eq!(display_name(""), "");
}

#[test]
fn parent_prefix_walks_up() {
    assert_eq!(parent_prefix("a/"), None);
    assert_eq!(parent_prefix("a/b/"), Some("a/"));
    assert_eq!(parent_prefix("a/b/c/"), Some("a/b/"));
}

#[test]
fn format_time_shapes_local_datetime() {
    // epoch 0 → 本地时区的 "YYYY-MM-DD HH:MM"（16 字符）；跨时区只验证形状
    let s = format_time(0);
    assert_eq!(s.len(), 16, "实际输出：{s}");
    assert_eq!(&s[4..5], "-");
    assert_eq!(&s[7..8], "-");
    assert_eq!(&s[10..11], " ");
    assert_eq!(&s[13..14], ":");
    // 非法时间戳：原样输出数字，不静默美化
    assert_eq!(format_time(i64::MIN), i64::MIN.to_string());
}

#[test]
fn collect_folder_uploads_nested_and_skips_junk() {
    let dir = std::env::temp_dir().join(format!(
        "cloudstorage-folder-up-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let nested = dir.join("photos").join("a");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(dir.join("photos").join("root.jpg"), b"r").unwrap();
    // 4 字节，用于断言收集时把大小带了出来（上传上限要靠它判断）
    std::fs::write(nested.join("cat.jpg"), b"cat!").unwrap();
    std::fs::write(dir.join("photos").join(".DS_Store"), b"x").unwrap();
    std::fs::write(dir.join("photos").join(".localized"), b"x").unwrap();
    std::fs::write(dir.join("photos").join("._hidden"), b"x").unwrap();
    std::fs::create_dir_all(dir.join("photos").join("empty")).unwrap();

    let mut files = collect_folder_uploads(&dir.join("photos")).unwrap();
    files.sort_by(|a, b| a.relative_key.cmp(&b.relative_key));
    let keys: Vec<_> = files.iter().map(|f| f.relative_key.as_str()).collect();
    assert_eq!(keys, ["photos/a/cat.jpg", "photos/root.jpg"]);
    assert_eq!(files[0].display_name, "cat.jpg");
    // 大小必须在目录递归时一并采集，否则上限判据在入队前拿不到值
    assert_eq!(files[0].size, 4, "cat.jpg 应为 4 字节");
    assert_eq!(files[1].size, 1, "root.jpg 应为 1 字节");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn collect_folder_uploads_rejects_file() {
    let path = std::env::temp_dir().join(format!("cloudstorage-not-dir-{}", std::process::id()));
    std::fs::write(&path, b"x").unwrap();
    let err = collect_folder_uploads(&path).unwrap_err();
    assert!(err.contains("不是目录"), "实际 {err}");
    std::fs::remove_file(&path).unwrap();
}

const MB: u64 = 1024 * 1024;

/// 上传大小上限的边界：0 = 不限制，且「上限」是**闭区间上界**（正好等于上限要放行）。
#[test]
fn upload_cap_boundary() {
    // 0 = 不限制：任何大小都放行（含 u64::MAX，且不能因乘法溢出而 panic）
    assert!(!upload_exceeds_cap(0, 0));
    assert!(!upload_exceeds_cap(10 * 1024 * MB, 0));
    assert!(!upload_exceeds_cap(u64::MAX, 0));

    // 闭区间上界：正好等于上限放行，多 1 字节才拦
    assert!(!upload_exceeds_cap(100 * MB, 100));
    assert!(upload_exceeds_cap(100 * MB + 1, 100));
    assert!(!upload_exceeds_cap(100 * MB - 1, 100));

    // 上限可设的最大值 5119 MB（严格小于 5 GB）
    assert!(!upload_exceeds_cap(
        MAX_UPLOAD_SIZE_MB_CEILING * MB,
        MAX_UPLOAD_SIZE_MB_CEILING
    ));
    assert!(upload_exceeds_cap(
        MAX_UPLOAD_SIZE_MB_CEILING * MB + 1,
        MAX_UPLOAD_SIZE_MB_CEILING
    ));

    // 小上限下的大文件
    assert!(upload_exceeds_cap(2 * MB, 1));
    assert!(!upload_exceeds_cap(1023 * 1024, 1));
}

#[test]
fn upload_cap_rejection_message_names_files_and_cap() {
    let single = upload_cap_rejection_message(&[("big.zip".into(), 2048 * MB)], 1024);
    assert!(single.contains("big.zip"), "{single}");
    assert!(single.contains("未上传"), "{single}");
    // 上限以人类可读形式出现
    assert!(
        single.contains("1.0 GB") || single.contains("1024.0 MB"),
        "{single}"
    );

    let many: Vec<(String, u64)> = (0..5).map(|ix| (format!("f{ix}.bin"), 2 * MB)).collect();
    let message = upload_cap_rejection_message(&many, 1);
    assert!(message.contains("5 个"), "{message}");
    assert!(message.contains("f0.bin"), "{message}");
    // 只点名前 3 个，其余用省略号收尾（避免状态条被长列表撑爆）
    assert!(message.contains("f2.bin"), "{message}");
    assert!(!message.contains("f3.bin"), "{message}");
    assert!(message.ends_with('…'), "{message}");
}

#[test]
fn is_directory_object_matches_trailing_slash_only() {
    // 七牛目录占位对象 key 以 / 结尾；普通文件（含无扩展名）不算目录
    assert!(is_directory_object("config/"));
    assert!(is_directory_object("a/b/c/"));
    assert!(!is_directory_object("config"));
    assert!(!is_directory_object("a/b/file.txt"));
    assert!(!is_directory_object("README"));
}

#[test]
fn preview_kind_classifies_extensions() {
    assert_eq!(preview_kind("logo.png"), PreviewKind::Image);
    assert_eq!(preview_kind("notes.txt"), PreviewKind::Text);
    assert_eq!(preview_kind("config.json"), PreviewKind::Text);
    assert_eq!(preview_kind("specs.pdf"), PreviewKind::System);
    assert_eq!(preview_kind("movie.mp4"), PreviewKind::System);
}

#[gpui::test]
fn text_preview_shows_last_line_and_copies_full_json(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        crate::init(cx);
    });
    let text = format!(r#"{{"data":"{}","tail":"结尾"}} "#, "x".repeat(11 * 1024));
    let services = Arc::new(AppServices::open_at(":memory:").expect("打开临时库"));
    let (view, cx) = cx.add_window_view(|_, cx| {
        let mut view = WorkspaceView::for_test(services, cx);
        view.selected_bucket = Some("test-bucket".into());
        view.entries = vec![entry_object("config.json"), entry_object("other.txt")];
        view.selected_object_key = Some("config.json".into());
        view.preview_overlay_open = true;
        view.preview_needs_focus = true;
        view.previewing = true;
        view
    });
    cx.update(|window, cx| {
        _ = window.draw(cx);
        view.update(cx, |view, cx| {
            view.previewing = false;
            view.preview_text = Some(text.clone());
            cx.notify();
        });
        _ = window.draw(cx);
    });
    let position = view.read_with(cx, |view, cx| {
        let editor = view.text_editor.as_ref().unwrap().read(cx);
        assert_eq!(editor.value().len(), text.len());
        editor.input_bounds().center()
    });
    cx.simulate_event(gpui::ScrollEvent {
        position,
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-10_000.))),
        ..Default::default()
    });
    cx.update(|window, cx| {
        _ = window.draw(cx);
        let editor = view.read(cx).text_editor.as_ref().unwrap().read(cx);
        let tail = editor
            .range_to_bounds(&(text.len() - 2..text.len() - 1))
            .expect("长行末尾没有布局");
        let viewport = editor.input_bounds();
        assert!(viewport.contains(&tail.center()), "长行末尾不在可视区域");
        assert!(
            viewport.bottom() - tail.bottom() < editor.line_height().unwrap(),
            "滚动到底仍在文本末尾留下多余空白"
        );
    });

    cx.simulate_keystrokes("cmd-a cmd-c");
    view.read_with(cx, |view, cx| {
        assert!(view.selected_object_keys.is_empty(), "全选命中了对象列表");
        let copied = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .expect("未复制到剪贴板");
        assert_eq!(copied.len(), text.len());
        assert!(copied == text, "剪贴板内容与原文不同");
    });

    cx.simulate_keystrokes("escape");
    assert!(!view.read_with(cx, |view, _| view.preview_overlay_open));

    cx.simulate_keystrokes("cmd-a");
    assert_eq!(
        view.read_with(cx, |view, _| view.selected_object_keys.len()),
        2
    );
}

#[test]
fn syntax_language_names_resolve_to_enabled_grammars() {
    // 这条守 Cargo.toml 里 gpui-component 的 feature：退回 `tree-sitter`（只带 JSON grammar）时，
    // 除 json 外的断言会全部失败。
    let registry = gpui_component::highlighter::LanguageRegistry::singleton();
    for (key, expected) in [
        ("data.json", "json"),
        ("app.js", "javascript"),
        ("app.jsx", "javascript"),
        ("app.ts", "typescript"),
        ("app.tsx", "tsx"),
        ("index.html", "html"),
        ("style.css", "css"),
        ("README.md", "markdown"),
        ("conf.yaml", "yaml"),
        ("Cargo.toml", "toml"),
        ("main.rs", "rust"),
        ("main.py", "python"),
        ("main.go", "go"),
        ("Main.java", "java"),
        ("App.kt", "kotlin"),
        ("App.swift", "swift"),
        ("lib.c", "c"),
        ("lib.h", "c"),
        ("lib.cpp", "cpp"),
        ("lib.hpp", "cpp"),
        ("App.cs", "csharp"),
        ("app.rb", "ruby"),
        ("index.php", "php"),
        ("init.lua", "lua"),
        ("Main.scala", "scala"),
        ("main.zig", "zig"),
        ("api.proto", "proto"),
        ("schema.graphql", "graphql"),
        ("run.sh", "bash"),
        ("run.zsh", "bash"),
        ("init.sql", "sql"),
        ("App.svelte", "svelte"),
        ("page.astro", "astro"),
        ("Makefile", "make"),
        ("README", "markdown"),
    ] {
        assert_eq!(syntax_language(key), expected, "{key} 的语言名");
        assert!(
            registry
                .language(expected)
                .is_some_and(|config| config.has_grammar()),
            "{expected} 不在已启用的 grammar 集里"
        );
    }
    // 无 grammar：文本类按 text 预览；xml 只有显示名（mime `text/xml` 与预览标签用），高亮回落纯文本
    assert_eq!(syntax_language("notes.txt"), "text");
    assert_eq!(syntax_language("table.csv"), "text");
    assert_eq!(syntax_language("service.log"), "text");
    assert_eq!(syntax_language("Dockerfile"), "text");
    assert_eq!(syntax_language("feed.xml"), "xml");
}

#[test]
fn text_preview_whitelist_covers_code_config_and_named_files() {
    for key in [
        "src/main.rs",
        "main.py",
        "main.go",
        "Main.java",
        "App.kt",
        "App.swift",
        "a.c",
        "a.h",
        "a.cpp",
        "a.hpp",
        "a.cs",
        "a.rb",
        "a.php",
        "a.lua",
        "a.scala",
        "a.zig",
        "a.proto",
        "a.graphql",
        "a.json",
        "a.js",
        "a.jsx",
        "a.ts",
        "a.tsx",
        "a.html",
        "a.htm",
        "a.css",
        "a.md",
        "a.yaml",
        "a.yml",
        "a.toml",
        "a.sh",
        "a.bash",
        "a.zsh",
        "a.sql",
        "a.svelte",
        "a.astro",
        "a.txt",
        "a.csv",
        "a.tsv",
        "a.log",
        "a.ini",
        "a.conf",
        "a.cfg",
        "a.env",
        "a.properties",
        "a.xml",
        "Dockerfile",
        "Makefile",
        "GNUmakefile",
        "README",
        "LICENSE",
        ".gitignore",
        ".env",
    ] {
        assert!(is_text_object(key), "{key} 应进入应用内文本预览");
    }
    // 图片走 Img、其余交系统 Quick Look
    for key in [
        "logo.png",
        "shot.jpg",
        "specs.pdf",
        "movie.mp4",
        "archive.zip",
        "notes",
    ] {
        assert!(!is_text_object(key), "{key} 不该进应用内文本预览");
    }
}

#[test]
fn text_preview_reads_last_path_segment_and_dot_files() {
    // 判据只看最后一段：目录名里带点不影响（取「最后一个点之后」的老写法会拿到 `v2/README`）
    assert_eq!(syntax_language("backup.v2/notes.md"), "markdown");
    assert!(!is_text_object("backup.v2/notes.xyz"));
    // 点开头整名识别：`.env` 命中文件名名单，`prod.env` 走扩展名，`.bashrc` 两边都不沾
    assert_eq!(syntax_language(".env"), "text");
    assert_eq!(syntax_language("prod.env"), "text");
    assert!(!is_text_object(".bashrc"));
    assert_eq!(syntax_language("conf/.gitignore"), "text");
    // 多段扩展名只看最后一段
    assert_eq!(syntax_language("archive.tar.json"), "json");
}

#[test]
fn object_menu_items_keep_product_order() {
    assert_eq!(
        object_menu_items(),
        vec![
            ObjectMenuItem::Details,
            ObjectMenuItem::CopyUrl,
            ObjectMenuItem::OtherLink,
            ObjectMenuItem::CopyKey,
            ObjectMenuItem::Markdown,
            ObjectMenuItem::Purge,
            ObjectMenuItem::Locate,
            ObjectMenuItem::Favorite,
            ObjectMenuItem::Download,
            ObjectMenuItem::Rename,
            ObjectMenuItem::CopyTo,
            ObjectMenuItem::MoveTo,
            ObjectMenuItem::Delete,
        ]
    );
}

#[test]
fn row_activation_requires_double_click() {
    // 单击只选中、不打开（对象→预览 / 目录→进入）：这条一旦放松成 >=1，
    // 单击就变成「选中 + 跳走」，与 Finder 语义和选中语义都冲突。
    assert!(!row_activation(1, false), "单击不得激活行");
    assert!(row_activation(2, false), "双击应激活行");
    assert!(row_activation(3, false), "三击同样是激活（平台连击计数）");
    // 行内重命名尚未收尾（校验失败残留 editor）时不激活，避免跳走丢编辑态
    assert!(!row_activation(2, true), "重命名中不得激活行");
}

#[test]
fn top_more_menu_items_keep_product_order() {
    // 「上传文件夹」已归到工具栏的「上传 ▾」，不在这里重复；
    // 按空间、对象、删除分组。
    assert_eq!(
        top_more_menu_items(),
        vec![
            TopMoreMenuItem::CreateFolder,
            TopMoreMenuItem::Favorite,
            TopMoreMenuItem::ShareDomains,
            TopMoreMenuItem::CdnHistory,
            TopMoreMenuItem::CopyTo,
            TopMoreMenuItem::MoveTo,
            TopMoreMenuItem::Delete,
        ]
    );
}

#[test]
fn upload_menu_lists_files_before_folder() {
    assert_eq!(
        upload_menu_items(),
        vec![UploadMenuItem::Files, UploadMenuItem::Folder]
    );
    assert_eq!(upload_menu_item_label(UploadMenuItem::Files), "上传文件…");
    assert_eq!(
        upload_menu_item_label(UploadMenuItem::Folder),
        "上传文件夹…"
    );
}

#[test]
fn copy_move_target_prefix_normalizes_and_rejects_invalid_paths() {
    assert_eq!(normalize_copy_move_target_prefix("").unwrap(), "");
    assert_eq!(
        normalize_copy_move_target_prefix("backup").unwrap(),
        "backup/"
    );
    assert_eq!(
        normalize_copy_move_target_prefix(" backup/2026/ ").unwrap(),
        "backup/2026/"
    );
    assert_eq!(
        normalize_copy_move_target_prefix("/absolute").unwrap_err(),
        "目标目录不能以 / 开头"
    );
    assert_eq!(
        normalize_copy_move_target_prefix("a/../b").unwrap_err(),
        "目标目录不能包含 .."
    );
}

#[test]
fn copy_move_target_keys_keep_file_names_and_allow_same_directory() {
    let keys = vec!["a/avatar.jpg".to_string(), "b/config.json".to_string()];
    assert_eq!(
        copy_move_target_keys(&keys, "backup").unwrap(),
        vec![
            ("a/avatar.jpg".to_string(), "backup/avatar.jpg".to_string()),
            (
                "b/config.json".to_string(),
                "backup/config.json".to_string()
            ),
        ]
    );
    // 目标 == 源（复制到当前目录）放行：提交时按同名冲突自动改名。
    assert_eq!(
        copy_move_target_keys(&["avatar.jpg".to_string()], "").unwrap(),
        vec![("avatar.jpg".to_string(), "avatar.jpg".to_string())]
    );
    assert!(
        copy_move_target_keys(&keys, "backup/flat/")
            .expect("different display names are safe")
            .iter()
            .all(|(_, target)| target.starts_with("backup/flat/"))
    );
    assert!(
        copy_move_target_keys(
            &["a/avatar.jpg".to_string(), "b/avatar.jpg".to_string()],
            "backup/"
        )
        .is_err()
    );
}

#[test]
fn copy_move_overlay_navigation_keeps_workspace_prefix_and_enter_blocks_while_loading() {
    let workspace_prefix = Some("main/current/".to_string());
    let mut overlay_prefix = "main/current/".to_string();
    let mut overlay_entries = vec![
        ListingEntry::CommonPrefix("main/current/photos/".into()),
        entry_object("main/current/readme.txt"),
    ];
    let mut overlay_state = AsyncState::Idle;

    prepare_copy_move_directory_load(
        &mut overlay_prefix,
        &mut overlay_entries,
        &mut overlay_state,
        "main/current/photos/".into(),
    );

    assert_eq!(workspace_prefix.as_deref(), Some("main/current/"));
    assert_eq!(overlay_prefix, "main/current/photos/");
    assert!(overlay_entries.is_empty(), "目录切换必须丢弃旧目录项");
    assert_eq!(overlay_state, AsyncState::Loading);
    assert!(
        !can_commit_copy_move(false, &overlay_state, None),
        "Input PressEnter 走 commit_copy_move；目录加载中必须和按钮一样禁止提交"
    );

    overlay_state = AsyncState::Idle;
    overlay_entries = vec![ListingEntry::CommonPrefix(
        "main/current/photos/raw/".into(),
    )];
    let parent = parent_prefix(&overlay_prefix)
        .map(str::to_string)
        .unwrap_or_default();
    prepare_copy_move_directory_load(
        &mut overlay_prefix,
        &mut overlay_entries,
        &mut overlay_state,
        parent,
    );

    assert_eq!(workspace_prefix.as_deref(), Some("main/current/"));
    assert_eq!(overlay_prefix, "main/current/");
    assert!(overlay_entries.is_empty(), "上一级也必须触发重新加载");
    assert_eq!(overlay_state, AsyncState::Loading);

    overlay_state = AsyncState::Idle;
    assert!(can_commit_copy_move(false, &overlay_state, None));
    assert!(!can_commit_copy_move(true, &overlay_state, None));
    assert!(!can_commit_copy_move(
        false,
        &overlay_state,
        Some("目标对象已存在")
    ));
}

#[test]
fn effective_default_download_dir_requires_existing_directory() {
    let dir = std::env::temp_dir().join(format!(
        "cloudstorage-dl-dir-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    // 未设置：None
    assert_eq!(effective_default_download_dir(None), None);
    // 目录不存在：None（面板退回 HOME）
    assert_eq!(effective_default_download_dir(Some(dir.as_path())), None);
    // 目录存在：原样返回
    std::fs::create_dir_all(&dir).unwrap();
    assert_eq!(
        effective_default_download_dir(Some(dir.as_path())),
        Some(dir.clone())
    );
    // 指向文件：None
    let file = dir.join("not-a-dir.txt");
    std::fs::write(&file, b"x").unwrap();
    assert_eq!(effective_default_download_dir(Some(file.as_path())), None);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn download_dest_path_takes_last_segment() {
    let dest_dir = PathBuf::from("/tmp/cloudstorage-test-dest");
    assert_eq!(
        download_dest_path(&dest_dir, "a/b/c/report.pdf"),
        dest_dir.join("report.pdf")
    );
    // 嵌套同名文件不互相覆盖路径的前缀部分：目录名作为整体拼接
    assert_eq!(
        download_dest_path(&dest_dir, "x/avatar.jpg"),
        PathBuf::from("/tmp/cloudstorage-test-dest/avatar.jpg")
    );
    // 扁平化语义：不同目录下同名文件落在同一目标路径。
    // 这是既有行为（传输引擎 File::create 覆盖写），测试锁死以免无意变更。
    assert_eq!(
        download_dest_path(&dest_dir, "a/avatar.jpg"),
        download_dest_path(&dest_dir, "b/avatar.jpg"),
        "同名展平 = 同目标路径（引擎覆盖写语义）"
    );
}

#[test]
fn copy_move_summary_lists_partial_failures() {
    assert_eq!(
        copy_move_summary(CopyMoveMode::Copy, 2, 0, &[]),
        "已复制 2 个对象"
    );
    assert_eq!(
        copy_move_summary(CopyMoveMode::Copy, 2, 1, &[]),
        "已复制 2 个对象（1 个因同名自动改名）"
    );
    assert_eq!(
        copy_move_summary(
            CopyMoveMode::Move,
            1,
            0,
            &[("a/b.txt".to_string(), "无权限".to_string())]
        ),
        "移动完成 1 个，失败 1 个：a/b.txt：无权限"
    );
}

#[test]
fn conflict_rename_candidate_inserts_before_extension() {
    assert_eq!(conflict_rename_candidate("photo.jpg", 1), "photo (1).jpg");
    assert_eq!(conflict_rename_candidate("photo.jpg", 12), "photo (12).jpg");
    assert_eq!(conflict_rename_candidate("README", 2), "README (2)");
    assert_eq!(conflict_rename_candidate(".gitignore", 1), ".gitignore (1)");
}

#[test]
fn resolve_copy_move_name_conflicts_keep_free_targets() {
    let (resolved, renamed) = resolve_copy_move_name_conflicts(
        vec![("x/a.txt".to_string(), "dir/a.txt".to_string())],
        &std::collections::BTreeSet::new(),
    );
    assert_eq!(
        resolved,
        vec![("x/a.txt".to_string(), "dir/a.txt".to_string())]
    );
    assert_eq!(renamed, 0);
}

#[test]
fn resolve_copy_move_name_conflicts_rename_until_free() {
    let existing = ["dir/a.txt", "dir/a (1).txt"]
        .into_iter()
        .map(str::to_string)
        .collect::<std::collections::BTreeSet<_>>();
    let (resolved, renamed) = resolve_copy_move_name_conflicts(
        vec![("x/a.txt".to_string(), "dir/a.txt".to_string())],
        &existing,
    );
    assert_eq!(
        resolved,
        vec![("x/a.txt".to_string(), "dir/a (2).txt".to_string())]
    );
    assert_eq!(renamed, 1);
}

#[test]
fn skip_self_move_targets_leaves_copy_alone_and_drops_same_dir_moves() {
    let targets = vec![
        ("dir/a.txt".to_string(), "dir/a.txt".to_string()),
        ("dir/b.txt".to_string(), "out/b.txt".to_string()),
    ];
    let (kept, skipped) = skip_self_move_targets(CopyMoveMode::Move, targets.clone());
    assert_eq!(skipped, 1);
    assert_eq!(
        kept,
        vec![("dir/b.txt".to_string(), "out/b.txt".to_string())]
    );

    let (kept, skipped) = skip_self_move_targets(CopyMoveMode::Copy, targets.clone());
    assert_eq!(skipped, 0);
    assert_eq!(kept, targets);
}

#[test]
fn resolve_copy_move_name_conflicts_copy_into_same_directory_renames() {
    // 复制到当前目录：目标 == 源（源必然存在于目标目录）→ 复制一份语义。
    let existing = ["dir/a.txt"]
        .into_iter()
        .map(str::to_string)
        .collect::<std::collections::BTreeSet<_>>();
    let (resolved, renamed) = resolve_copy_move_name_conflicts(
        vec![("dir/a.txt".to_string(), "dir/a.txt".to_string())],
        &existing,
    );
    assert_eq!(
        resolved,
        vec![("dir/a.txt".to_string(), "dir/a (1).txt".to_string())]
    );
    assert_eq!(renamed, 1);
}

#[test]
fn resolve_copy_move_name_conflicts_avoid_names_taken_by_this_batch() {
    // 第二个源的目标名虽不在远端，但已被本批第一个改名占走 → 继续顺延。
    let existing = ["dir/a.txt"]
        .into_iter()
        .map(str::to_string)
        .collect::<std::collections::BTreeSet<_>>();
    let (resolved, renamed) = resolve_copy_move_name_conflicts(
        vec![
            ("x/a.txt".to_string(), "dir/a.txt".to_string()),
            ("y/a (1).txt".to_string(), "dir/a (1).txt".to_string()),
        ],
        &existing,
    );
    assert_eq!(resolved[0].1, "dir/a (1).txt");
    assert_eq!(resolved[1].1, "dir/a (1) (1).txt");
    assert_eq!(renamed, 2);
}

#[test]
fn resolve_copy_move_name_conflicts_rename_without_extension() {
    let existing = ["dir/README"]
        .into_iter()
        .map(str::to_string)
        .collect::<std::collections::BTreeSet<_>>();
    let (resolved, renamed) = resolve_copy_move_name_conflicts(
        vec![("x/README".to_string(), "dir/README".to_string())],
        &existing,
    );
    assert_eq!(
        resolved,
        vec![("x/README".to_string(), "dir/README (1)".to_string())]
    );
    assert_eq!(renamed, 1);
}

#[test]
fn selection_pure_logic_plain_click_replaces_selection_with_the_clicked_row() {
    // 普通单击将选区替换为单个文件 `{clicked}`。
    // 行高亮 / 复选框 / 状态条「已选 1 项」/ 右键菜单 / 顶部工具栏 读的都是同一份集合。
    let keys = vec!["a".to_string(), "b".to_string(), "c".to_string()];
    let current: indexmap::IndexSet<String> = ["b".to_string()].into_iter().collect();
    let intent = ObjectSelectionIntent {
        command: false,
        shift: false,
        select_all: false,
        clicked_index: Some(2),
    };
    let (next, anchor, preview) = apply_object_selection(
        intent,
        &keys,
        &current,
        Some(1),
        ClickedEntry::Object("c".into()),
    );
    assert_eq!(
        next.iter().cloned().collect::<Vec<_>>(),
        vec!["c".to_string()],
        "普通单击把勾选集合替换为点击项"
    );
    assert!(!next.contains("b"), "之前选过 / 看过的行不应被累加进来");
    assert_eq!(anchor, Some(2), "锚点跟到点击项，随后的 ⇧ 范围才有起点");
    assert!(preview, "普通单击应触发预览");

    // 再单击另一行：同样是替换而不是累加——否则「点几行看一眼，再按删除」
    // 会把它们一起删掉（旧缺陷）。
    let (next, anchor, _) = apply_object_selection(
        ObjectSelectionIntent {
            command: false,
            shift: false,
            select_all: false,
            clicked_index: Some(0),
        },
        &keys,
        &next,
        Some(2),
        ClickedEntry::Object("a".into()),
    );
    assert_eq!(
        next.iter().cloned().collect::<Vec<_>>(),
        vec!["a".to_string()],
        "第二次普通单击替换掉上一次的选中国，不会累加"
    );
    assert_eq!(anchor, Some(0));
}

#[test]
fn selection_pure_logic_command_click_toggles() {
    let keys = vec!["a".to_string(), "b".to_string(), "c".to_string()];
    let current: indexmap::IndexSet<String> =
        ["a".to_string(), "b".to_string()].into_iter().collect();
    // ⌘Click 已选中的 b → 取消
    let intent = ObjectSelectionIntent {
        command: true,
        shift: false,
        select_all: false,
        clicked_index: Some(1),
    };
    let (next, anchor, preview) = apply_object_selection(
        intent,
        &keys,
        &current,
        Some(1),
        ClickedEntry::Object("b".into()),
    );
    assert_eq!(next.len(), 1);
    assert!(next.contains("a"));
    assert_eq!(anchor, Some(1));
    assert!(!preview);

    // ⌘Click 未选中的 c → 追加
    let intent = ObjectSelectionIntent {
        command: true,
        shift: false,
        select_all: false,
        clicked_index: Some(2),
    };
    let (next, _, preview) = apply_object_selection(
        intent,
        &keys,
        &current,
        Some(0),
        ClickedEntry::Object("c".into()),
    );
    assert_eq!(next.len(), 3);
    assert!(!preview);
}

#[test]
fn selection_pure_logic_shift_click_range_selects() {
    let keys = (0..5).map(|i| i.to_string()).collect::<Vec<_>>();
    let current: indexmap::IndexSet<String> = ["1".to_string()].into_iter().collect();
    // 锚点 1，⇧Click 3 → 选 1..=3
    let intent = ObjectSelectionIntent {
        command: false,
        shift: true,
        select_all: false,
        clicked_index: Some(3),
    };
    let (next, anchor, preview) = apply_object_selection(
        intent,
        &keys,
        &current,
        Some(1),
        ClickedEntry::Object("3".into()),
    );
    assert_eq!(next.len(), 3);
    assert!(next.contains("1") && next.contains("2") && next.contains("3"));
    assert_eq!(anchor, Some(1), "⇧Click 不改变锚点");
    assert!(!preview);

    // ⌘⇧Click：增量（追加范围，不清空原选择）
    let intent = ObjectSelectionIntent {
        command: true,
        shift: true,
        select_all: false,
        clicked_index: Some(4),
    };
    let (next, _, _) = apply_object_selection(
        intent,
        &keys,
        &current,
        Some(1),
        ClickedEntry::Object("4".into()),
    );
    assert_eq!(next.len(), 4);
    assert!(next.contains("1"), "原选中保留");
}

#[test]
fn selection_pure_logic_select_all_and_no_hit() {
    let keys = vec!["a".to_string(), "b".to_string()];
    let current: indexmap::IndexSet<String> = ["a".to_string()].into_iter().collect();
    // ⌘A 全选
    let intent = ObjectSelectionIntent {
        command: false,
        shift: false,
        select_all: true,
        clicked_index: None,
    };
    let (next, _, preview) =
        apply_object_selection(intent, &keys, &current, None, ClickedEntry::None);
    assert_eq!(next.len(), 2);
    assert!(!preview);

    // 未命中任何条目（ClickedEntry::None）：清空集合与锚点。
    // 列表空白点击不走这里——容器直接调 clear_object_selection，
    // 它还要一并关掉行内菜单与详情弹层（纯函数表达不了）。
    let intent = ObjectSelectionIntent {
        command: false,
        shift: false,
        select_all: false,
        clicked_index: None,
    };
    let (next, anchor, _) =
        apply_object_selection(intent, &keys, &current, Some(0), ClickedEntry::None);
    assert!(next.is_empty());
    assert_eq!(anchor, None);
}

#[test]
fn selection_pure_logic_prefix_click_keeps_selection() {
    let keys = vec!["a".to_string()];
    let current: indexmap::IndexSet<String> = ["a".to_string()].into_iter().collect();
    let intent = ObjectSelectionIntent {
        command: false,
        shift: false,
        select_all: false,
        clicked_index: Some(0),
    };
    // 文件多选计算忽略目录。目录单选由行事件独立处理。
    let (next, anchor, preview) = apply_object_selection(
        intent,
        &keys,
        &current,
        Some(0),
        ClickedEntry::CommonPrefix("dir/".into()),
    );
    assert_eq!(next, current);
    assert_eq!(anchor, Some(0));
    assert!(!preview);
}

#[test]
fn delete_summary_lists_names_for_multiple() {
    assert_eq!(delete_summary(&["a/b.txt".into()]), "");
    assert_eq!(
        delete_summary(&["a/1.txt".into(), "b/2.txt".into()]),
        "（1.txt、2.txt）"
    );
    let many: Vec<String> = ["1", "2", "3", "4", "5"]
        .iter()
        .map(|s| format!("x/{s}.txt"))
        .collect();
    assert_eq!(delete_summary(&many), "（1.txt、2.txt、3.txt 等 5 个）");
}

#[test]
fn delete_summary_handles_missing_extensions() {
    assert_eq!(delete_summary(&["a/b".into(), "c".into()]), "（b、c）");
}

#[test]
fn preview_download_error_message_hides_html_and_lists_checks() {
    let html = r#"API 错误 (HTTP 403): download_object: <html>
<head><title>403 Forbidden</title></head>
<body><center><h1>403 Forbidden</h1></center></body>
</html>"#;
    let message = preview_download_error_message("private-bucket", "report/a.pdf", html);

    assert!(message.contains("无法预览"));
    assert!(message.contains("远端拒绝访问"));
    assert!(message.contains("Bucket `private-bucket`"));
    assert!(message.contains("a.pdf"));
    assert!(message.contains("七牛"));
    assert!(message.contains("下载域名"));
    assert!(message.contains("阿里云 OSS"));
    assert!(message.contains("Endpoint/区域"));
    assert!(message.contains("RAM 权限"));
    assert!(message.contains("腾讯云 COS"));
    assert!(message.contains("地域"));
    assert!(!message.contains("<html>"), "不应暴露原始 HTML");
    assert!(!message.contains("<title>"), "不应暴露原始 HTML");
}

#[test]
fn sanitize_remote_error_truncates_long_plain_text() {
    let error = "x".repeat(400);
    let sanitized = sanitize_remote_error(&error);
    assert!(sanitized.ends_with('…'));
    assert!(sanitized.chars().count() <= 301);
}

#[test]
fn rename_target_key_replaces_last_segment_only() {
    assert_eq!(
        rename_target_key("a/b/c.txt", "d.txt").unwrap(),
        "a/b/d.txt"
    );
    assert_eq!(rename_target_key("top.txt", "new.txt").unwrap(), "new.txt");
    // 无扩展名：替换最后一段
    assert_eq!(rename_target_key("a/b", "c").unwrap(), "a/c");
    // 目录前缀保持（含中文）
    assert_eq!(
        rename_target_key("报告/2024/summary.pdf", "2025.pdf").unwrap(),
        "报告/2024/2025.pdf"
    );
}

#[test]
fn rename_target_key_rejects_invalid_names() {
    assert!(rename_target_key("a/b", "").is_err(), "空名");
    assert!(rename_target_key("a/b", "  ").is_err(), "纯空白");
    assert!(
        rename_target_key("a/b", "x/y").is_err(),
        "含 / 等于移动目录，禁止"
    );
    assert!(rename_target_key("a/b", ".").is_err());
    assert!(rename_target_key("a/b", "..").is_err());
}

#[test]
fn rename_target_key_allows_dotfiles_and_inner_dots() {
    // .gitignore 这类点开头的名字合法；名字中间的点也合法
    assert_eq!(
        rename_target_key("a/b", ".gitignore").unwrap(),
        "a/.gitignore"
    );
    assert_eq!(rename_target_key("a/b.tar.gz", "c.zip").unwrap(), "a/c.zip");
}

#[test]
fn rename_validation_message_reports_modal_errors() {
    let entries = vec![entry_object("dir/existing.jpg")];
    assert_eq!(
        rename_validation_message("dir/avatar.jpg", "avatar.jpg", &entries).as_deref(),
        Some("请输入一个不同的新名称")
    );
    assert_eq!(
        rename_validation_message("dir/avatar.jpg", "bad/name.jpg", &entries).as_deref(),
        Some("名称不能包含 /")
    );
    assert_eq!(
        rename_validation_message("dir/avatar.jpg", "existing.jpg", &entries).as_deref(),
        Some("目标名称已存在：existing.jpg，请换一个名字")
    );
    assert!(rename_validation_message("dir/avatar.jpg", "next.jpg", &entries).is_none());
}

#[test]
fn create_folder_target_key_keeps_current_prefix() {
    assert_eq!(create_folder_target_key(None, "photos").unwrap(), "photos/");
    assert_eq!(
        create_folder_target_key(Some("reports/2026/"), "q1").unwrap(),
        "reports/2026/q1/"
    );
    assert_eq!(
        create_folder_target_key(None, "  photos  ").unwrap(),
        "photos/"
    );
}

#[test]
fn breadcrumb_prefixes_build_click_targets() {
    assert!(breadcrumb_prefixes(None).is_empty());
    assert_eq!(
        breadcrumb_prefixes(Some("firmware/cp-es-c101/")),
        vec![
            ("firmware".to_string(), "firmware/".to_string()),
            ("cp-es-c101".to_string(), "firmware/cp-es-c101/".to_string()),
        ]
    );
    // 多余的 `/` 与重复段照实保留（服务端返回什么就展示什么）
    assert_eq!(
        breadcrumb_prefixes(Some("a//b/")),
        vec![
            ("a".to_string(), "a/".to_string()),
            ("b".to_string(), "a/b/".to_string()),
        ]
    );
    // 无尾斜杠（异常数据防御）：仍能生成段
    assert_eq!(
        breadcrumb_prefixes(Some("orphan")),
        vec![("orphan".to_string(), "orphan/".to_string())]
    );
    // Unicode 目录名按 `/` 正确切分
    assert_eq!(
        breadcrumb_prefixes(Some("报告/2026/")),
        vec![
            ("报告".to_string(), "报告/".to_string()),
            ("2026".to_string(), "报告/2026/".to_string()),
        ]
    );
}

#[test]
fn collapse_breadcrumb_short_paths_keep_all_segments() {
    let segments = breadcrumb_prefixes(Some("a/b/c/"));
    assert!(collapse_breadcrumb(&segments).is_none());
}

#[test]
fn collapse_breadcrumb_long_paths_expose_hidden_ancestors_and_tail() {
    let segments = breadcrumb_prefixes(Some("l1/l2/l3/l4/l5/l6/"));
    let (hidden, tail) = collapse_breadcrumb(&segments).expect("6 段应触发折叠");
    // `…` 菜单列出所有被折叠的祖先（l2/l3/l4 被收起，各自带跳转前缀）
    assert_eq!(
        hidden,
        vec![
            ("l2".to_string(), "l1/l2/".to_string()),
            ("l3".to_string(), "l1/l2/l3/".to_string()),
            ("l4".to_string(), "l1/l2/l3/l4/".to_string()),
        ]
    );
    // 首段（l1，由调用方保留）+ 最后两段保留
    assert_eq!(
        tail,
        vec![
            ("l5".to_string(), "l1/l2/l3/l4/l5/".to_string()),
            ("l6".to_string(), "l1/l2/l3/l4/l5/l6/".to_string()),
        ]
    );
}

#[test]
fn create_folder_validation_message_reports_errors() {
    let entries = vec![
        ListingEntry::CommonPrefix("photos/".into()),
        entry_object("reports/"),
    ];
    assert_eq!(
        create_folder_validation_message(None, "", &entries).as_deref(),
        Some("目录名不能为空")
    );
    assert_eq!(
        create_folder_validation_message(None, "a/b", &entries).as_deref(),
        Some("目录名不能包含 /")
    );
    assert_eq!(
        create_folder_validation_message(None, "photos", &entries).as_deref(),
        Some("目录已存在：photos")
    );
    assert_eq!(
        create_folder_validation_message(None, "reports", &entries).as_deref(),
        Some("目录已存在：reports")
    );
    assert!(create_folder_validation_message(None, "next", &entries).is_none());
}

#[test]
fn context_menu_converges_onto_the_right_clicked_row() {
    // 行内操作列删除后，右键是行级动作唯一贴着行的入口。它必须把被右键的那一行
    // 纳入选择——否则菜单里的下载/重命名/删除没有目标（Finder 语义）。
    //
    // 契约分两段，缺一不可：
    // ① `open_object_menu` 先调 `select_object_for_row_action`，保证被右键的行在集合里；
    // ② 再由 `menu_targets_for(.., keep_selection = true)` 取整批作为菜单目标。
    // 兜底：即使 selection 为空，menu_targets_for 也必须回落成 `[key]`，
    // 绝不能返回空表把右键菜单 7 项全置灰（旧缺陷）。
    let entries = vec![
        ListingEntry::CommonPrefix("photos/".into()),
        entry_object("a.txt"),
        entry_object("b.txt"),
    ];
    let empty: indexmap::IndexSet<String> = indexmap::IndexSet::new();
    assert_eq!(
        menu_targets_for("a.txt", &empty, true),
        vec!["a.txt".to_string()],
        "空选择时 menu_targets_for 兜底返回 [key]，不会让菜单全禁用"
    );

    // ① 的收敛：锚点用**对象下标**（`object_selection_ix` 跳过目录前缀），
    // 右键 a.txt 后按 ⇧ 扩展的范围必须从 a.txt 开始，而不是从显示槽位算。
    // 这里把它会写进去的集合与锚点显式摆出来，逐条断言。
    let mut selection: indexmap::IndexSet<String> = indexmap::IndexSet::new();
    selection.insert("a.txt".to_string());
    let anchor = object_selection_ix(&entries, "a.txt");
    assert_eq!(anchor, Some(0), "锚点是对象下标，不能用显示槽位");
    assert_ne!(
        anchor,
        display_slot_of_key(&entries, &[0, 1, 2], "a.txt"),
        "对象下标与显示槽位在含目录的列表里必须不同，否则说明测例选错了"
    );

    // ② 目标：右键 a.txt 后菜单作用于 a.txt。
    assert_eq!(
        menu_targets_for("a.txt", &selection, true),
        vec!["a.txt".to_string()]
    );

    // 右键已在多选里的行：整批仍是目标（批量语义不变）。
    let multi: indexmap::IndexSet<String> =
        ["a.txt", "b.txt"].iter().map(|s| s.to_string()).collect();
    assert_eq!(
        menu_targets_for("b.txt", &multi, true),
        vec!["a.txt".to_string(), "b.txt".to_string()]
    );
}

#[test]
fn object_rows_have_no_inline_action_column() {
    // 结构护栏：对象行只由「勾选 / 名称 / 大小 / 时间」四段组成。行内再塞图标按钮
    // （下载 + ⋯）会让密集列表变吵，而且它们与右键菜单共用同一份动作，属于冗余入口。
    // 这条测试盯的是源码里不出现行内按钮的 id——比肉眼复查可靠。
    let source = include_str!("object_list.rs");
    for retired in ["row-download", "row-actions", "col_action_width"] {
        assert!(
            !source.contains(retired),
            "对象列表不该再有行内操作列残留：{retired}"
        );
    }
}

fn entry_object(key: &str) -> ListingEntry {
    ListingEntry::Object(CloudObject {
        key: key.into(),
        size: 1,
        mime_type: None,
        etag: None,
        put_time_millis: 0,
    })
}

#[test]
fn menu_targets_follow_the_entry_point() {
    // 右键入口（keep_selection = true）：open_object_menu 已按 Finder 语义把该行纳入
    // 选择，所以目标就是选择集。
    // ⋯ 入口（keep_selection = false）：**不改选择**，目标是这一行；若该行本就在多选里，
    // 则整批仍是目标（批量操作语义不变）。
    let selection: indexmap::IndexSet<String> =
        ["a.txt", "b.txt"].iter().map(|s| s.to_string()).collect();

    assert_eq!(
        menu_targets_for("b.txt", &selection, true),
        vec!["a.txt".to_string(), "b.txt".to_string()]
    );

    // ⋯ 点在「已在选择里」的行 → 整批（顺序保持）
    assert_eq!(
        menu_targets_for("b.txt", &selection, false),
        vec!["a.txt".to_string(), "b.txt".to_string()]
    );

    // ⋯ 点在「没选中」的行 → 只有这一行。**这条是安全关键**：
    // 若回落成选择集，菜单里的删除/下载会去打别的行。
    assert_eq!(
        menu_targets_for("c.txt", &selection, false),
        vec!["c.txt".to_string()]
    );

    // 空选择 + ⋯ → 只有该行
    let empty = indexmap::IndexSet::new();
    assert_eq!(
        menu_targets_for("c.txt", &empty, false),
        vec!["c.txt".to_string()]
    );

    // 兜底：空选择 + keep_selection=true 也必须返回 [key]，不能是空表
    // （空表会让 object_menu_enabled 把右键菜单 7 项全部置灰）。
    assert_eq!(
        menu_targets_for("c.txt", &empty, true),
        vec!["c.txt".to_string()]
    );
}

/// 方案 A 端到端（纯函数层）：右键一个**未勾选**的文件行。
///
/// 右键把选择收敛到当前文件并启用适用的对象操作，收藏仅用于目录。
#[test]
fn right_click_unselected_file_converges_selection_and_enables_all_items() {
    let entries = vec![
        ListingEntry::CommonPrefix("photos/".into()),
        entry_object("a.txt"),
        entry_object("b.txt"),
    ];
    let key = "a.txt";
    // 先把选择清空，模拟「未勾选任何行」。
    let mut selection = indexmap::IndexSet::new();
    let anchor = object_selection_ix(&entries, key);
    assert_eq!(anchor, Some(0));

    // 收敛：集合 = {key}（与 selected_object_key 一致，状态条显示「已选 1 项」）
    selection.clear();
    selection.insert(key.to_string());

    let targets = menu_targets_for(key, &selection, false);
    assert_eq!(targets, vec![key.to_string()], "目标就是被右键的这一行");

    let enabled = object_menu_enabled(&targets, &entries);
    assert!(
        object_menu_items()
            .into_iter()
            .zip(enabled)
            .all(|(item, enabled)| enabled == (item != ObjectMenuItem::Favorite))
    );
}

/// 方案 A：右键一条**已在多选里**的文件行 → 保持整组多选；
/// 批量动作可用，单文件动作（详情 / 定位 / 重命名…）禁用。
#[test]
fn right_click_selected_multi_file_keeps_batch_and_disables_single_file_items() {
    let entries = vec![entry_object("a.txt"), entry_object("b.txt")];
    let selection: indexmap::IndexSet<String> =
        ["a.txt", "b.txt"].iter().map(|s| s.to_string()).collect();
    let targets = menu_targets_for("b.txt", &selection, false);
    assert_eq!(
        targets,
        vec!["a.txt".to_string(), "b.txt".to_string()],
        "右键已在多选里的行保持整组"
    );

    let enabled = object_menu_items()
        .into_iter()
        .zip(object_menu_enabled(&targets, &entries))
        .collect::<Vec<_>>();
    let on = |item: ObjectMenuItem| {
        enabled
            .iter()
            .find(|(candidate, _)| *candidate == item)
            .map(|(_, on)| *on)
            .unwrap()
    };
    assert!(on(ObjectMenuItem::Download));
    assert!(on(ObjectMenuItem::CopyTo));
    assert!(on(ObjectMenuItem::MoveTo));
    assert!(on(ObjectMenuItem::Delete));
    assert!(!on(ObjectMenuItem::Details));
    assert!(on(ObjectMenuItem::CopyUrl));
    assert!(!on(ObjectMenuItem::Rename));
}

#[test]
fn normalize_prefix_query_distinguishes_relative_and_bucket_paths() {
    let docs = Some("docs/");
    for (dir, raw, expected) in [
        (None, "  photos/2024  ", "photos/2024"),
        (None, "/photos/", "photos/"),
        (docs, " /logs ", "logs"),
        (docs, " //logs/ ", "logs/"),
        (docs, "2025", "docs/2025"),
        (docs, "docs/季度报告", "docs/docs/季度报告"),
        (docs, "  计划/开发/  ", "docs/计划/开发/"),
        (Some("a//b/"), "file", "a//b/file"),
    ] {
        assert_eq!(normalize_prefix_query(dir, raw).as_deref(), Some(expected));
    }
    for empty in ["", "   ", "/", " /// "] {
        assert_eq!(normalize_prefix_query(docs, empty), None);
    }
}

#[test]
fn display_slot_accounts_for_directory_prefixes() {
    // 虚拟列表的 item 下标 = 显示顺序里的槽位；目录前缀也占槽位。
    // 这条守着键盘导航「把选中行滚进视野」不会滚错位置。
    let entries = vec![
        ListingEntry::CommonPrefix("photos/".into()),
        entry_object("a.txt"),
        ListingEntry::CommonPrefix("reports/".into()),
        entry_object("b.txt"),
    ];
    let natural: Vec<usize> = (0..entries.len()).collect();
    assert_eq!(display_slot_of_key(&entries, &natural, "a.txt"), Some(1));
    assert_eq!(display_slot_of_key(&entries, &natural, "b.txt"), Some(3));

    // 反序（模拟「名称降序」排序）后槽位随之改变
    let reversed = vec![3, 2, 1, 0];
    assert_eq!(display_slot_of_key(&entries, &reversed, "b.txt"), Some(0));
    assert_eq!(display_slot_of_key(&entries, &reversed, "a.txt"), Some(2));

    // 被过滤掉（不在显示顺序里）或不存在 → 没有槽位，不滚
    assert_eq!(display_slot_of_key(&entries, &[2, 0], "b.txt"), None);
    assert_eq!(display_slot_of_key(&entries, &natural, "missing.txt"), None);
}

#[test]
fn object_selection_ix_ignores_directory_prefixes() {
    let entries = vec![
        ListingEntry::CommonPrefix("photos/".into()),
        entry_object("a.txt"),
        ListingEntry::CommonPrefix("reports/".into()),
        entry_object("b.txt"),
    ];
    assert_eq!(object_selection_ix(&entries, "a.txt"), Some(0));
    assert_eq!(object_selection_ix(&entries, "b.txt"), Some(1));
    assert_eq!(object_selection_ix(&entries, "missing.txt"), None);
}

#[test]
fn directory_mixed_keyboard_multi_select_blocks_rename_then_single_rename_keeps_prefix() {
    let entries = vec![
        ListingEntry::CommonPrefix("photos/".into()),
        entry_object("photos/a.jpg"),
        ListingEntry::CommonPrefix("reports/".into()),
        entry_object("reports/b.pdf"),
        entry_object("reports/c.pdf"),
    ];
    let keys = object_keys(&entries);
    assert_eq!(keys, ["photos/a.jpg", "reports/b.pdf", "reports/c.pdf"]);

    // Keyboard path: ⌘A selects objects only; directory prefixes are ignored.
    let select_all = ObjectSelectionIntent {
        command: false,
        shift: false,
        select_all: true,
        clicked_index: None,
    };
    let empty = indexmap::IndexSet::new();
    let (multi, anchor, preview) =
        apply_object_selection(select_all, &keys, &empty, None, ClickedEntry::None);
    assert_eq!(multi.len(), 3);
    assert!(multi.contains("photos/a.jpg"));
    assert!(multi.contains("reports/b.pdf"));
    assert!(multi.contains("reports/c.pdf"));
    assert_eq!(anchor, None);
    assert!(!preview);
    assert!(
        multi.len() > 1,
        "Return rename must be blocked for multi-select"
    );

    // Pointer/keyboard recovery path: select one object from the mixed table.
    let b_ix = object_selection_ix(&entries, "reports/b.pdf").expect("b.pdf object index");
    let single_click = ObjectSelectionIntent {
        command: false,
        shift: false,
        select_all: false,
        clicked_index: Some(b_ix),
    };
    // 行级作用域（行级按钮 / ⋯ 菜单的行为）：把作用域收敛到这一行——集合就是 `{key}`。
    let (scoped, scope_anchor, preview) = apply_object_selection(
        single_click,
        &keys,
        &indexmap::IndexSet::new(),
        anchor,
        ClickedEntry::Object("reports/b.pdf".into()),
    );
    assert_eq!(
        scoped.iter().cloned().collect::<Vec<_>>(),
        vec!["reports/b.pdf".to_string()],
        "行级作用域 = 集合收敛为单元素 {{点击项}}（方案 A 单一真源）"
    );
    assert_eq!(scope_anchor, Some(1));
    assert!(preview);
    assert!(scoped.len() <= 1, "行级作用域下单行重命名不被多选挡住");

    // Rename changes only the last segment and detects visible conflicts.
    let renamed = rename_target_key("reports/b.pdf", "renamed.pdf").unwrap();
    assert_eq!(renamed, "reports/renamed.pdf");
    assert!(!object_key_exists(&entries, &renamed));
    let conflict = rename_target_key("reports/b.pdf", "c.pdf").unwrap();
    assert_eq!(conflict, "reports/c.pdf");
    assert!(object_key_exists(&entries, &conflict));
}

#[test]
fn directory_mixed_shift_range_and_command_toggle_use_object_indexes() {
    let entries = vec![
        ListingEntry::CommonPrefix("photos/".into()),
        entry_object("photos/a.jpg"),
        ListingEntry::CommonPrefix("reports/".into()),
        entry_object("reports/b.pdf"),
        ListingEntry::CommonPrefix("archive/".into()),
        entry_object("archive/c.txt"),
        entry_object("archive/d.txt"),
    ];
    let keys = object_keys(&entries);
    assert_eq!(
        keys,
        [
            "photos/a.jpg",
            "reports/b.pdf",
            "archive/c.txt",
            "archive/d.txt"
        ]
    );

    // 普通点击第二个对象建立锚点：entries 下标是 3，对象序号必须是 1。
    let b_ix = object_selection_ix(&entries, "reports/b.pdf").expect("b.pdf object index");
    let single_click = ObjectSelectionIntent {
        command: false,
        shift: false,
        select_all: false,
        clicked_index: Some(b_ix),
    };
    let empty = indexmap::IndexSet::new();
    let (selected, anchor, preview) = apply_object_selection(
        single_click,
        &keys,
        &empty,
        None,
        ClickedEntry::Object("reports/b.pdf".into()),
    );
    assert_eq!(
        selected.iter().cloned().collect::<Vec<_>>(),
        vec!["reports/b.pdf".to_string()],
        "普通单击 = 勾选集合替换为点击项（方案 A 单一真源）"
    );
    assert_eq!(anchor, Some(1));
    assert!(preview);

    // ⇧Click 第四个对象：跨过目录前缀，只选对象序号 1..=3。
    let d_ix = object_selection_ix(&entries, "archive/d.txt").expect("d.txt object index");
    let shift_click = ObjectSelectionIntent {
        command: false,
        shift: true,
        select_all: false,
        clicked_index: Some(d_ix),
    };
    let (range, anchor, preview) = apply_object_selection(
        shift_click,
        &keys,
        &selected,
        anchor,
        ClickedEntry::Object("archive/d.txt".into()),
    );
    assert_eq!(range.len(), 3);
    assert!(!range.contains("photos/a.jpg"));
    assert!(range.contains("reports/b.pdf"));
    assert!(range.contains("archive/c.txt"));
    assert!(range.contains("archive/d.txt"));
    assert_eq!(anchor, Some(1), "⇧Click 不改变锚点");
    assert!(!preview);

    // ⌘Click 取消中间对象：集合移除该对象，锚点更新为它的对象序号 2。
    let c_ix = object_selection_ix(&entries, "archive/c.txt").expect("c.txt object index");
    let command_click = ObjectSelectionIntent {
        command: true,
        shift: false,
        select_all: false,
        clicked_index: Some(c_ix),
    };
    let (toggled, anchor, preview) = apply_object_selection(
        command_click,
        &keys,
        &range,
        anchor,
        ClickedEntry::Object("archive/c.txt".into()),
    );
    assert_eq!(toggled.len(), 2);
    assert!(toggled.contains("reports/b.pdf"));
    assert!(!toggled.contains("archive/c.txt"));
    assert!(toggled.contains("archive/d.txt"));
    assert_eq!(anchor, Some(2));
    assert!(!preview);
}

#[test]
fn directory_mixed_reverse_shift_range_uses_object_indexes() {
    let entries = vec![
        ListingEntry::CommonPrefix("photos/".into()),
        entry_object("photos/a.jpg"),
        ListingEntry::CommonPrefix("reports/".into()),
        entry_object("reports/b.pdf"),
        ListingEntry::CommonPrefix("archive/".into()),
        entry_object("archive/c.txt"),
        entry_object("archive/d.txt"),
    ];
    let keys = object_keys(&entries);

    // 普通点击最后一个对象建立锚点：entries 下标是 6，对象序号必须是 3。
    let d_ix = object_selection_ix(&entries, "archive/d.txt").expect("d.txt object index");
    let single_click = ObjectSelectionIntent {
        command: false,
        shift: false,
        select_all: false,
        clicked_index: Some(d_ix),
    };
    let empty = indexmap::IndexSet::new();
    let (selected, anchor, preview) = apply_object_selection(
        single_click,
        &keys,
        &empty,
        None,
        ClickedEntry::Object("archive/d.txt".into()),
    );
    assert_eq!(
        selected.iter().cloned().collect::<Vec<_>>(),
        vec!["archive/d.txt".to_string()],
        "普通单击 = 勾选集合替换为点击项（方案 A 单一真源）"
    );
    assert_eq!(anchor, Some(3));
    assert!(preview);

    // ⇧Click 靠前对象：从锚点 3 反向选到对象序号 1，目录前缀不参与范围。
    let b_ix = object_selection_ix(&entries, "reports/b.pdf").expect("b.pdf object index");
    let reverse_shift = ObjectSelectionIntent {
        command: false,
        shift: true,
        select_all: false,
        clicked_index: Some(b_ix),
    };
    let (range, anchor, preview) = apply_object_selection(
        reverse_shift,
        &keys,
        &selected,
        anchor,
        ClickedEntry::Object("reports/b.pdf".into()),
    );
    assert_eq!(range.len(), 3);
    assert!(!range.contains("photos/a.jpg"));
    assert!(range.contains("reports/b.pdf"));
    assert!(range.contains("archive/c.txt"));
    assert!(range.contains("archive/d.txt"));
    assert_eq!(anchor, Some(3), "反向 ⇧Click 也不改变锚点");
    assert!(!preview);
}

fn entry_object_sized(key: &str, size: u64, time: i64) -> ListingEntry {
    ListingEntry::Object(CloudObject {
        key: key.into(),
        size,
        mime_type: None,
        etag: None,
        put_time_millis: time,
    })
}

#[test]
fn sort_entries_natural_keeps_listing_order_within_groups_but_puts_dirs_first() {
    // `Natural` 的「原序」只保证**组内**不动：目录仍然恒排在对象前（Finder 语义，
    // 参照实现亦然）。这条曾经写成「恒等映射」，把「前缀夹在中间不动」当成了预期，
    // 于是默认视图里目录会被 provider 的返回顺序推到整张表最后。
    let entries = vec![
        entry_object("z.txt"),
        ListingEntry::CommonPrefix("a/".into()),
        entry_object("m.txt"),
        ListingEntry::CommonPrefix("b/".into()),
    ];
    assert_eq!(
        sort_entries(&entries, ObjectSort::Natural),
        vec![1, 3, 0, 2]
    );
}

#[test]
fn sort_entries_name_asc_puts_dirs_first_case_insensitive() {
    let entries = vec![
        entry_object("Zebra.txt"),
        ListingEntry::CommonPrefix("Apple/".into()),
        entry_object("apple.txt"),
    ];
    let order = sort_entries(&entries, ObjectSort::NameAsc);
    let names: Vec<String> = order
        .iter()
        .map(|&i| match &entries[i] {
            ListingEntry::CommonPrefix(p) => p.clone(),
            ListingEntry::Object(o) => o.key.clone(),
        })
        .collect();
    // 目录恒在对象前；对象大小写不敏感字典序
    assert_eq!(names, vec!["Apple/", "apple.txt", "Zebra.txt"]);
}

#[test]
fn sort_entries_name_desc_reverses_objects_keeps_dirs_first() {
    let entries = vec![
        entry_object("a.txt"),
        entry_object("b.txt"),
        ListingEntry::CommonPrefix("dir/".into()),
    ];
    let order = sort_entries(&entries, ObjectSort::NameDesc);
    let names: Vec<String> = order
        .iter()
        .map(|&i| match &entries[i] {
            ListingEntry::CommonPrefix(p) => p.clone(),
            ListingEntry::Object(o) => o.key.clone(),
        })
        .collect();
    assert_eq!(names, vec!["dir/", "b.txt", "a.txt"]);
}

#[test]
fn sort_entries_size_and_time_desc() {
    let entries = vec![
        entry_object_sized("small", 1, 100),
        entry_object_sized("big", 999, 50),
        entry_object_sized("newest", 10, 300),
    ];
    let by_size = sort_entries(&entries, ObjectSort::SizeDesc);
    let keys: Vec<&str> = by_size
        .iter()
        .map(|&i| match &entries[i] {
            ListingEntry::Object(o) => o.key.as_str(),
            _ => "",
        })
        .collect();
    assert_eq!(keys, vec!["big", "newest", "small"]);

    let by_time = sort_entries(&entries, ObjectSort::TimeDesc);
    let keys: Vec<&str> = by_time
        .iter()
        .map(|&i| match &entries[i] {
            ListingEntry::Object(o) => o.key.as_str(),
            _ => "",
        })
        .collect();
    assert_eq!(keys, vec!["newest", "small", "big"]);
}

#[test]
fn object_sort_column_headers_cycle_independently() {
    assert_eq!(ObjectSort::Natural.cycle_name(), ObjectSort::NameAsc);
    assert_eq!(ObjectSort::NameAsc.cycle_name(), ObjectSort::NameDesc);
    assert_eq!(ObjectSort::NameDesc.cycle_name(), ObjectSort::Natural);
    assert_eq!(ObjectSort::SizeDesc.cycle_name(), ObjectSort::NameAsc);

    assert_eq!(ObjectSort::Natural.cycle_size(), ObjectSort::SizeDesc);
    assert_eq!(ObjectSort::SizeDesc.cycle_size(), ObjectSort::Natural);
    assert_eq!(ObjectSort::NameAsc.cycle_size(), ObjectSort::SizeDesc);

    assert_eq!(ObjectSort::Natural.cycle_time(), ObjectSort::TimeDesc);
    assert_eq!(ObjectSort::TimeDesc.cycle_time(), ObjectSort::Natural);

    assert_eq!(ObjectSort::NameAsc.name_mark(), " ↑");
    assert_eq!(ObjectSort::NameDesc.name_mark(), " ↓");
    assert_eq!(ObjectSort::Natural.name_mark(), "");
    assert_eq!(ObjectSort::SizeDesc.size_mark(), " ↓");
    assert_eq!(ObjectSort::TimeDesc.time_mark(), " ↓");
    assert_eq!(ObjectSort::NameAsc.label(), Some("名称 A→Z"));
    assert_eq!(ObjectSort::Natural.label(), None);
}

#[test]
fn visible_object_keys_skip_prefixes_and_follow_display_order() {
    let entries = vec![
        ListingEntry::CommonPrefix("photos/".into()),
        entry_object("b.txt"),
        entry_object("a.txt"),
    ];
    assert_eq!(
        visible_object_keys(&entries, &[0, 1, 2]),
        vec!["b.txt".to_string(), "a.txt".to_string()]
    );
    assert_eq!(
        visible_object_keys(&entries, &[2, 0, 1]),
        vec!["a.txt".to_string(), "b.txt".to_string()]
    );
}

#[test]
fn keyboard_nav_moves_primary_and_stops_at_ends() {
    let keys = vec!["a".into(), "b".into(), "c".into()];
    let selection: indexmap::IndexSet<String> = ["a".into()].into_iter().collect();
    let (next, anchor, target) = apply_object_keyboard_nav(
        &keys,
        &selection,
        Some("a"),
        Some(0),
        ObjectNavDirection::Next,
        false,
    );
    assert_eq!(
        next.iter().cloned().collect::<Vec<_>>(),
        vec!["b".to_string()],
        "不带动词的方向键 = 勾选集合替换为导航到的项（方案 A 单一真源）"
    );
    assert_eq!(anchor, Some(1));
    assert_eq!(target, 1, "主选 = keys[target]，由调用方取");

    let (end, end_anchor, end_target) = apply_object_keyboard_nav(
        &keys,
        &next,
        Some("b"),
        Some(1),
        ObjectNavDirection::Next,
        false,
    );
    let (stay, stay_anchor, stay_target) = apply_object_keyboard_nav(
        &keys,
        &end,
        Some("c"),
        end_anchor,
        ObjectNavDirection::Next,
        false,
    );
    assert_eq!(stay, end, "到末尾再按 ↓：集合仍不动");
    assert_eq!(stay_anchor, Some(2), "到末尾再按 ↓ 停住");
    assert_eq!(end_target, 2);
    assert_eq!(stay_target, 2);
}

#[test]
fn keyboard_nav_without_selection_picks_first_or_last() {
    let keys = vec!["a".into(), "b".into(), "c".into()];
    let empty = indexmap::IndexSet::new();
    let (next, anchor, target) =
        apply_object_keyboard_nav(&keys, &empty, None, None, ObjectNavDirection::Next, false);
    assert_eq!(
        next.iter().cloned().collect::<Vec<_>>(),
        vec!["a".to_string()],
        "方向键 = 勾选集合替换为导航到的项"
    );
    assert_eq!(anchor, Some(0));
    assert_eq!(target, 0);

    let (prev, prev_anchor, prev_target) =
        apply_object_keyboard_nav(&keys, &empty, None, None, ObjectNavDirection::Prev, false);
    assert_eq!(
        prev.iter().cloned().collect::<Vec<_>>(),
        vec!["c".to_string()],
        "反方向同理"
    );
    assert_eq!(prev_anchor, Some(2));
    assert_eq!(prev_target, 2);
}

#[test]
fn keyboard_nav_shift_extends_from_anchor() {
    let keys = vec!["a".into(), "b".into(), "c".into(), "d".into()];
    let selection: indexmap::IndexSet<String> = ["b".into()].into_iter().collect();
    let (next, anchor, target) = apply_object_keyboard_nav(
        &keys,
        &selection,
        Some("b"),
        Some(1),
        ObjectNavDirection::Next,
        true,
    );
    assert_eq!(
        next.iter().cloned().collect::<Vec<_>>(),
        vec!["b".to_string(), "c".to_string()]
    );
    assert_eq!(anchor, Some(1), "⇧ 不改锚点");
    assert_eq!(target, 2);

    let (next, anchor, target) = apply_object_keyboard_nav(
        &keys,
        &next,
        Some("c"),
        anchor,
        ObjectNavDirection::Next,
        true,
    );
    assert_eq!(
        next.iter().cloned().collect::<Vec<_>>(),
        vec!["b".to_string(), "c".to_string(), "d".to_string()]
    );
    assert_eq!(anchor, Some(1));
    assert_eq!(target, 3);
}

#[test]
fn keyboard_nav_shift_prev_uses_primary_not_set_last() {
    let keys = vec!["a".into(), "b".into(), "c".into()];
    let selection: indexmap::IndexSet<String> =
        ["a".into(), "b".into(), "c".into()].into_iter().collect();
    // 主选在 a（集合最后一项是 c）：⇧↑ 应从 a 再往前，停在 a
    let (next, anchor, target) = apply_object_keyboard_nav(
        &keys,
        &selection,
        Some("a"),
        Some(0),
        ObjectNavDirection::Prev,
        true,
    );
    assert_eq!(target, 0);
    assert_eq!(anchor, Some(0));
    assert_eq!(
        next.iter().cloned().collect::<Vec<_>>(),
        vec!["a".to_string()]
    );
}

#[test]
fn keyboard_nav_empty_keys_clears() {
    let selection: indexmap::IndexSet<String> = ["ghost".into()].into_iter().collect();
    let (next, anchor, target) = apply_object_keyboard_nav(
        &[],
        &selection,
        Some("ghost"),
        Some(0),
        ObjectNavDirection::Next,
        false,
    );
    assert!(next.is_empty());
    assert_eq!(anchor, None);
    assert_eq!(target, 0);
}

#[test]
fn provider_icon_distinguishes_vendors() {
    // 账号行只显示账号名，图标是区分服务商的唯一视觉线索，三家必须互不相同
    let icons = [
        provider_icon(ProviderKind::Qiniu),
        provider_icon(ProviderKind::Aliyun),
        provider_icon(ProviderKind::Tencent),
    ];
    assert!(matches!(icons[0], IconName::Globe));
    assert!(matches!(icons[1], IconName::Building2));
    assert!(matches!(icons[2], IconName::HardDrive));
    // IconName 没有 PartialEq，用 path() 做去重判据
    let paths: Vec<String> = icons.iter().map(|i| i.clone().path().to_string()).collect();
    for (ix, path) in paths.iter().enumerate() {
        assert!(
            !paths[..ix].contains(path),
            "服务商图标重复：{path}（第 {ix} 项）"
        );
    }
}

#[test]
fn cached_copy_matches_requires_suffix_and_prefix() {
    // 缓存文件名 = {nanos}-{display_name}；后缀命中且 nanos 前缀非空
    assert!(cached_copy_matches(
        Some(std::path::Path::new("/tmp/preview/123-a b.png")),
        "x/a b.png"
    ));
    // key 不同 → 不复用
    assert!(!cached_copy_matches(
        Some(std::path::Path::new("/tmp/preview/123-a b.png")),
        "x/other.png"
    ));
    // 纯名字相等（没有 nanos 前缀）不算命中——防止 /tmp/report.pdf 这种
    // 巧合路径被误判为 report.pdf 的缓存
    assert!(!cached_copy_matches(
        Some(std::path::Path::new("/tmp/report.pdf")),
        "report.pdf"
    ));
    // 无缓存 / 空 key
    assert!(!cached_copy_matches(None, "a"));
    assert!(!cached_copy_matches(
        Some(std::path::Path::new("/tmp/1-a")),
        ""
    ));
}

#[gpui::test]
fn create_folder_input_rerenders_while_typing(cx: &mut gpui::TestAppContext) {
    cx.update(|app| {
        gpui_component::init(app);
        crate::init(app);
    });
    let services = Arc::new(AppServices::open_at(":memory:").unwrap());
    let mut workspace = None;
    let (_, cx) = cx.add_window_view(|w, cx| {
        let view = cx.new(|cx| WorkspaceView::for_test(services, cx));
        workspace = Some(view.clone());
        gpui_component::Root::new(view, w, cx)
    });
    let view = workspace.unwrap();
    cx.update(|w, _| w.activate_window());
    cx.run_until_parked();
    cx.simulate_resize(gpui::size(px(1024.), px(680.)));
    let input = cx.update(|w, cx| {
        view.update(cx, |v, cx| {
            v.selected_bucket = Some("test".into());
            // 内存库中没有该账号，后台在查询本地账号时就会失败。
            v.selected_account_id = Some("missing".into());
            v.accounts = vec![Account {
                id: "missing".into(),
                name: "测试".into(),
                provider: ProviderKind::Qiniu,
                access_key: "offline".into(),
                created_at_millis: 1,
            }];
            v.buckets = vec![Bucket {
                name: "test".into(),
                kind: ProviderKind::Qiniu,
                region: None,
            }];
            v.current_prefix = Some("docs/".into());
            v.search_prefix = Some("other".into());
            v.open_create_folder_overlay(w, cx);
            v.create_folder_input.clone().unwrap()
        })
    });
    cx.run_until_parked();
    let submit = cx.debug_bounds("create-folder-submit").unwrap().center();
    cx.simulate_click(submit, gpui::Modifiers::default());
    cx.run_until_parked();
    assert!(view.read_with(cx, |v, _| v.create_folder_error.is_none()));
    cx.update(|w, cx| input.update(cx, |i, cx| i.replace_all("demo", w, cx)));
    cx.run_until_parked();
    cx.simulate_click(submit, gpui::Modifiers::default());
    cx.run_until_parked();
    view.read_with(cx, |v, cx| {
        assert!(
            v.create_folder_error
                .as_deref()
                .is_some_and(|s| s.contains("新建目录失败"))
        );
        assert_eq!(input.read(cx).value().as_ref(), "demo");
        assert_eq!(v.current_prefix.as_deref(), Some("docs/"));
        assert_eq!(v.search_prefix.as_deref(), Some("other"));
    });
    cx.update(|w, cx| {
        input.update(cx, |i, cx| {
            i.replace_all("archive", w, cx);
            i.focus(w, cx);
        })
    });
    assert!(view.read_with(cx, |v, _| v.create_folder_error.is_none()));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(view.read_with(cx, |v, _| v.create_folder_error.is_some()));
}

#[test]
fn create_folder_starts_empty_with_a_placeholder() {
    // 输入框用占位符提示，而不是预填「新建目录」当真名——预填内容容易被
    // 手滑连同名字一起提交。
    let source = include_str!("folder.rs");
    let ctor = source
        .split("let editor = cx.new(|cx| InputState::new(window, cx)")
        .nth(1)
        .and_then(|tail| tail.split(';').next())
        .expect("找不到输入框构造");
    assert!(
        ctor.contains(".placeholder("),
        "应以 placeholder 提供提示：{ctor}"
    );
    assert!(!ctor.contains("default_value"), "不该预填默认值：{ctor}");
}

#[test]
fn directory_of_prefix_cuts_search_prefix_back_to_a_directory() {
    // 前缀搜索允许不以 `/` 结尾的前缀；上传/新建目录/复制移动的落点必须是目录，
    // 否则 key 会被拼成 `2025a.txt`
    assert_eq!(directory_of_prefix(None), None);
    assert_eq!(directory_of_prefix(Some("2025")), None);
    assert_eq!(directory_of_prefix(Some("photos/")), Some("photos/"));
    assert_eq!(directory_of_prefix(Some("photos/2025")), Some("photos/"));
    assert_eq!(directory_of_prefix(Some("a/b/c/")), Some("a/b/c/"));
}

#[test]
fn preview_owner_distinguishes_same_named_objects() {
    // 只比文件名后缀会把 a/x.txt 的缓存当成 b/x.txt（或别的账号同名桶）打开
    assert_ne!(
        preview_owner("acc", "bkt", "a/x.txt"),
        preview_owner("acc", "bkt", "b/x.txt")
    );
    assert_ne!(
        preview_owner("acc1", "bkt", "x.txt"),
        preview_owner("acc2", "bkt", "x.txt")
    );
}

#[gpui::test]
fn workspace_modals_center_within_safe_bounds_except_command_palette(
    cx: &mut gpui::TestAppContext,
) {
    use crate::workspace::test_ui as harness;

    fn assert_centered_and_safe(cx: &mut gpui::VisualTestContext, selector: &'static str) {
        let card = harness::assert_visible(cx, selector);
        let win = cx.update(|w, _| w.viewport_size());
        let pad = tokens::pad_stage().as_f32();
        let top = card.top().as_f32();
        let bottom = card.bottom().as_f32();
        let left = card.left().as_f32();
        let right = card.right().as_f32();
        assert!(
            top >= pad - 0.5
                && bottom <= win.height.as_f32() - pad + 0.5
                && left >= pad - 0.5
                && right <= win.width.as_f32() - pad + 0.5,
            "{selector} 侵入视口安全边距 {pad}pt：{card:?} / {win:?}"
        );
        let top_gap = top;
        let bottom_gap = win.height.as_f32() - bottom;
        assert!(
            (top_gap - bottom_gap).abs() <= 1.5,
            "{selector} 未垂直居中：top_gap={top_gap}, bottom_gap={bottom_gap}, card={card:?}, win={win:?}"
        );
    }

    for (size, scale) in [
        (gpui::size(px(1280.), px(820.)), 1.0_f32),
        (gpui::size(px(720.), px(520.)), 1.4_f32),
    ] {
        let (workspace, cx) = harness::setup(cx, scale);
        cx.simulate_resize(size);
        cx.update(|_, cx| {
            workspace.update(cx, |v, cx| {
                let account = Account {
                    id: "acc-modal-test".into(),
                    name: "测试账号".into(),
                    provider: ProviderKind::Aliyun,
                    access_key: "ak".into(),
                    created_at_millis: 0,
                };
                v.accounts = vec![account.clone()];
                v.selected_account_id = Some(account.id);
                v.buckets = vec![Bucket {
                    name: "demo-bucket".into(),
                    kind: ProviderKind::Aliyun,
                    region: Some("oss-cn-hangzhou".into()),
                }];
                v.selected_bucket = Some("demo-bucket".into());
                v.entries = vec![entry_object("docs/readme.txt")];
                v.selected_object_key = Some("docs/readme.txt".into());
                cx.notify();
            });
        });
        harness::draw(cx);

        // 1. 账号表单（sheet_mask：居中且点击背景不关闭）
        cx.update(|w, cx| {
            workspace.update(cx, |v, cx| v.handle_open_add_modal(&AddAccount, w, cx));
        });
        harness::draw(cx);
        assert_centered_and_safe(cx, "account-modal-card");
        cx.simulate_click(point(px(4.), px(4.)), Default::default());
        harness::draw(cx);
        assert!(
            workspace.read_with(cx, |v, _| v.account_modal.is_some()),
            "账号表单点击背景不应关闭"
        );
        cx.update(|_, cx| {
            workspace.update(cx, |v, cx| {
                v.account_modal = None;
                cx.notify();
            });
        });
        harness::draw(cx);

        // 2. 新建目录（sheet_mask：居中且点击背景不关闭）
        cx.update(|w, cx| {
            workspace.update(cx, |v, cx| v.open_create_folder_overlay(w, cx));
        });
        harness::draw(cx);
        assert_centered_and_safe(cx, "create-folder-card");
        cx.simulate_click(point(px(4.), px(4.)), Default::default());
        harness::draw(cx);
        assert!(
            workspace.read_with(cx, |v, _| v.create_folder_input.is_some()),
            "新建目录点击背景不应关闭"
        );
        cx.update(|w, cx| {
            workspace.update(cx, |v, cx| v.close_create_folder_overlay(w, cx));
        });
        harness::draw(cx);

        // 3. 复制 / 移动到（sheet_mask：居中且点击背景不关闭）
        cx.update(|w, cx| {
            workspace.update(cx, |v, cx| {
                v.open_copy_move_overlay(CopyMoveMode::Copy, w, cx)
            });
        });
        harness::draw(cx);
        assert_centered_and_safe(cx, "copy-move-card");
        cx.simulate_click(point(px(4.), px(4.)), Default::default());
        harness::draw(cx);
        assert!(
            workspace.read_with(cx, |v, _| v.copy_move.is_some()),
            "复制移动点击背景不应关闭"
        );
        cx.update(|w, cx| {
            workspace.update(cx, |v, cx| v.close_copy_move_overlay(w, cx));
        });
        harness::draw(cx);

        // 4. 高级搜索（sheet_mask：居中且点击背景不关闭）
        cx.update(|w, cx| {
            workspace.update(cx, |v, cx| v.open_advanced_search(w, cx));
        });
        harness::draw(cx);
        assert_centered_and_safe(cx, "advanced-search-sheet");
        cx.simulate_click(point(px(4.), px(4.)), Default::default());
        harness::draw(cx);
        assert!(
            workspace.read_with(cx, |v, _| v.advanced_search_overlay_open()),
            "高级搜索点击背景不应关闭"
        );
        cx.update(|w, cx| {
            workspace.update(cx, |v, cx| v.close_advanced_search(w, cx));
        });
        harness::draw(cx);

        // 5. 分享域名弹层（sheet_mask：居中且点击背景不关闭）
        cx.update(|w, cx| {
            workspace.update(cx, |v, cx| v.share_selected(ShareAction::Manage, w, cx));
        });
        harness::draw(cx);
        assert_centered_and_safe(cx, "sharing-sheet");
        cx.simulate_click(point(px(4.), px(4.)), Default::default());
        harness::draw(cx);
        assert!(
            workspace.read_with(cx, |v, _| v.sharing.open()),
            "分享弹层点击背景不应关闭"
        );
        cx.update(|w, cx| {
            workspace.update(cx, |v, cx| v.close_share(w, cx));
        });
        harness::draw(cx);

        // 6. 版本说明（sheet_mask：居中且点击背景不关闭）
        cx.update(|w, cx| {
            workspace.update(cx, |v, cx| v.show_current_release(w, cx));
        });
        harness::draw(cx);
        assert_centered_and_safe(cx, "release-dialog-card");
        cx.simulate_click(point(px(4.), px(4.)), Default::default());
        harness::draw(cx);
        assert!(
            workspace.read_with(cx, |v, _| v.release.open()),
            "版本说明点击背景不应关闭"
        );
        cx.update(|w, cx| {
            workspace.update(cx, |v, cx| v.close_release(w, cx));
        });
        harness::draw(cx);

        // 7. 对象详情（mask：居中且点击背景关闭）
        cx.update(|w, cx| {
            workspace.update(cx, |v, cx| v.open_details_overlay(w, cx));
        });
        harness::draw(cx);
        assert_centered_and_safe(cx, "details-card");
        cx.simulate_click(point(px(4.), px(4.)), Default::default());
        harness::draw(cx);
        assert!(
            workspace.read_with(cx, |v, _| !v.details_overlay_open),
            "对象详情点击背景应关闭"
        );

        // 8. 对象预览（mask：居中且点击背景关闭）
        cx.update(|_, cx| {
            workspace.update(cx, |v, cx| {
                v.preview_overlay_open = true;
                v.preview_text = Some("hello\nworld".into());
                cx.notify();
            });
        });
        harness::draw(cx);
        assert_centered_and_safe(cx, "preview-card");
        cx.simulate_click(point(px(4.), px(4.)), Default::default());
        harness::draw(cx);
        assert!(
            workspace.read_with(cx, |v, _| !v.preview_overlay_open),
            "对象预览点击背景应关闭"
        );

        // 9. 确认层（mask：居中且安全边距内）
        let _rx = cx.update(|w, cx| {
            workspace.update(cx, |v, cx| {
                v.prompt_sheet(
                    w,
                    cx,
                    "modal-layout-prompt",
                    PromptTone::Info,
                    ui::download_icon(),
                    "确认操作",
                    "用于校验确认层居中定位与高度上限。",
                    None,
                    vec![
                        PromptButtonSpec::new("取消", PromptButtonStyle::Ghost),
                        PromptButtonSpec::new("继续", PromptButtonStyle::Primary),
                    ],
                    0,
                )
            })
        });
        harness::draw(cx);
        assert_centered_and_safe(cx, "decision-card");
        cx.update(|w, cx| {
            workspace.update(cx, |v, cx| v.cancel_prompt(w, cx));
        });
        harness::draw(cx);

        // 10. 命令面板 ⌘K：保持顶部 96pt 浮起（不参与居中）
        cx.update(|w, cx| {
            workspace.update(cx, |v, cx| {
                v.handle_open_command_palette(&OpenCommandPalette, w, cx)
            });
        });
        harness::draw(cx);
        let palette = harness::assert_visible(cx, "command-palette-card");
        assert!(
            (palette.top().as_f32() - 96.0).abs() <= 1.0,
            "命令面板应维持 top=96pt：{palette:?}"
        );
    }
}
