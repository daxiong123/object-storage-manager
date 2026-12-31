//! 对象多选语义：纯函数（单测锁死）+ 点击/键盘处理器。

use super::*;

impl ObjectSelectionIntent {
    /// 普通单击或方向键移动时，选区只保留目标文件。
    ///
    /// 这是「未加修饰键」的唯一定义处——`apply_object_selection` 用它决定是否动集合，
    /// 调用方也用它决定「主选取点击项」还是「取集合末项」，两边不会走偏。
    pub(crate) fn plain_click(&self) -> bool {
        !self.command && !self.shift && !self.select_all
    }
}

/// 计算点击后的选中集合。`ordered_keys` 是当前列表中全部对象 key
/// （按展示顺序，不含目录前缀）；`selection` 是当前选中集合（有序）；
/// `anchor` 是范围选择的起点（上次普通/⌘点击的对象下标）。
pub(crate) fn apply_object_selection(
    intent: ObjectSelectionIntent,
    ordered_keys: &[String],
    selection: &indexmap::IndexSet<String>,
    anchor: Option<usize>,
    clicked: ClickedEntry,
) -> (indexmap::IndexSet<String>, Option<usize>, bool) {
    // 返回 (新选中集合, 新锚点, 是否触发预览)
    if intent.select_all {
        let all: indexmap::IndexSet<String> = ordered_keys.iter().cloned().collect();
        return (all, anchor, false);
    }
    match clicked {
        ClickedEntry::CommonPrefix(_) => (selection.clone(), anchor, false),
        ClickedEntry::None => (indexmap::IndexSet::new(), None, false),
        ClickedEntry::Object(key) => {
            let Some(ix) = intent.clicked_index else {
                return (selection.clone(), anchor, false);
            };
            if intent.shift {
                // ⇧Click：锚点→点击项范围；⌘⇧ 增量（保留原选择），纯 ⇧ 重置为范围
                let start = anchor.unwrap_or(ix).min(ix);
                let end = anchor.unwrap_or(ix).max(ix);
                let mut next = if intent.command {
                    selection.clone()
                } else {
                    indexmap::IndexSet::new()
                };
                for key in ordered_keys[start..=end].iter() {
                    next.insert(key.clone());
                }
                return (next, anchor, false);
            }
            if intent.command {
                // ⌘Click：切换；锚点更新为点击项（Finder 语义）
                let mut next = selection.clone();
                if next.shift_remove(&key) {
                    // 取消选中：锚点仍指向点击项
                    return (next, Some(ix), false);
                }
                next.insert(key);
                return (next, Some(ix), false);
            }
            // 不带动词的点击（`plain_click()`）：**替换**为单元素集合 `{key}` —— 方案 A
            // 「单一选择真源」：行高亮、复选框、状态条「已选 1 项」、顶部工具栏与右键菜单
            // 读的都是 `selected_object_keys`，不允许出现「行高亮但集合空」的分裂态。
            // 多选仍然只来自显式动作（⌘Click / ⇧Click / 复选框 / ⌘A）。
            let mut next = indexmap::IndexSet::new();
            next.insert(key);
            (next, Some(ix), true)
        }
    }
}

/// 键盘导航纯决策：`keys` 是当前**展示顺序**下的对象 key（不含目录前缀）。
/// `anchor` 与 `keys` 同一坐标系。⇧ 扩选复用 `apply_object_selection` 的范围语义。
pub(crate) fn apply_object_keyboard_nav(
    keys: &[String],
    selection: &indexmap::IndexSet<String>,
    primary: Option<&str>,
    anchor: Option<usize>,
    direction: ObjectNavDirection,
    extend: bool,
) -> (indexmap::IndexSet<String>, Option<usize>, usize) {
    if keys.is_empty() {
        return (indexmap::IndexSet::new(), None, 0);
    }
    let current = primary
        .and_then(|key| keys.iter().position(|candidate| candidate == key))
        .or_else(|| {
            selection
                .last()
                .and_then(|key| keys.iter().position(|candidate| candidate == key))
        });
    let target = match (current, direction) {
        (None, ObjectNavDirection::Next) => 0,
        (None, ObjectNavDirection::Prev) => keys.len() - 1,
        (Some(index), ObjectNavDirection::Next) => (index + 1).min(keys.len() - 1),
        (Some(index), ObjectNavDirection::Prev) => index.saturating_sub(1),
    };
    let intent = ObjectSelectionIntent {
        command: false,
        shift: extend,
        select_all: false,
        clicked_index: Some(target),
    };
    let (next, next_anchor, _) = apply_object_selection(
        intent,
        keys,
        selection,
        if extend { anchor.or(current) } else { current },
        ClickedEntry::Object(keys[target].clone()),
    );
    (next, next_anchor, target)
}

/// 展示顺序下的对象 key（跳过目录前缀）。键盘导航与 Shift 范围用这套顺序。
pub(crate) fn visible_object_keys(
    entries: &[ListingEntry],
    display_order: &[usize],
) -> Vec<String> {
    display_order
        .iter()
        .filter_map(|&index| entries.get(index).and_then(object_key))
        .map(str::to_string)
        .collect()
}

/// 列表行「激活」判据：单击只做选择，**双击整行**才打开（对象 → 预览、目录 → 进入）。
///
/// Finder 语义。抽成纯函数是为了让两处行渲染（对象行 / 目录行）共用同一条判据，
/// 免得日后一处改了一处没改；单测锁死「单击不激活」这一点——把判据放松成
/// `>= 1` 会让单击既选中又打开，等于回到「点一下就跳走」。
///
/// 双击编辑中的名称只选择文本，不能激活对象预览。
pub(crate) fn row_activation(click_count: usize, renaming: bool) -> bool {
    click_count >= 2 && !renaming
}

pub(super) fn object_selection_ix(entries: &[ListingEntry], key: &str) -> Option<usize> {
    entries
        .iter()
        .filter_map(object_key)
        .position(|object_key| object_key == key)
}

pub(super) fn object_keys(entries: &[ListingEntry]) -> Vec<String> {
    entries
        .iter()
        .filter_map(object_key)
        .map(str::to_string)
        .collect()
}

impl WorkspaceView {
    /// 清空多选与主选（切桶/翻页/删除后）。
    pub(super) fn clear_object_selection(&mut self) {
        self.selected_object_key = None;
        self.selected_object_keys.clear();
        self.selection_anchor = None;
        self.discard_rename();
        self.object_menu_open = None;
        self.toolbar_menu = None;
        self.details_overlay_open = false;
    }

    pub(super) fn selected_cloud_object(&self) -> Option<&CloudObject> {
        let key = self.selected_object_key.as_ref()?;
        self.entries.iter().find_map(|e| match e {
            ListingEntry::Object(o) if o.key == *key => Some(o),
            _ => None,
        })
    }

    pub(super) fn selected_object_keys_vec(&self) -> Vec<String> {
        if self.selected_object_keys.is_empty() {
            self.selected_cloud_object()
                .map(|object| vec![object.key.clone()])
                .unwrap_or_default()
        } else {
            self.selected_object_keys.iter().cloned().collect()
        }
    }

    /// 把作用域**收敛到这一行**（右键未选中行 / 双击预览行）。
    ///
    /// 方案 A（单一选择真源）：集合收敛为单元素 `{key}`，与主选（行高亮）严格一致。
    /// 以前这里清空集合、只留主选，于是右键一个未勾选的行时：
    /// 行变蓝、复选框空、状态条「已选 1 项」不出现、`object_menu_targets` 变成空表
    /// 把右键菜单 7 项全部置灰。现在四条读同一份状态，不可能再分裂。
    pub(super) fn select_object_for_row_action(&mut self, key: &str) {
        let anchor = object_selection_ix(&self.entries, key);
        let mut next = indexmap::IndexSet::new();
        next.insert(key.to_string());
        self.selected_object_keys = next;
        self.selected_object_key = Some(key.to_string());
        self.selection_anchor = anchor;
        self.discard_rename();
    }

    /// 将行点击转换为选择意图，交给 `apply_object_selection` 计算并回写。
    /// 双击预览由行激活回调单独处理。
    pub(super) fn handle_object_row_click(
        &mut self,
        clicked: ClickedEntry,
        modifiers: gpui::Modifiers,
        cx: &mut Context<Self>,
    ) {
        // 文件夹只能作为单独的下载目标，不能进入按文件索引计算的多选范围。
        if let ClickedEntry::CommonPrefix(prefix) = &clicked {
            if modifiers.platform && self.selected_download_directory() == Some(prefix.as_str()) {
                self.clear_object_selection();
                cx.notify();
            } else {
                self.select_download_directory(prefix, cx);
            }
            return;
        }
        self.discard_rename();
        let (baseline, baseline_anchor) =
            (self.selected_object_keys.clone(), self.selection_anchor);
        // ⇧Click 的范围按**屏幕上的显示顺序**算（与键盘 ⇧↑↓ 同一套）：按服务商返回顺序算
        // 的话，表头排序后选中的是夹在两者之间的「别的行」，直接喂给 ⌘⌫ / 批量下载会误删。
        // 锚点在状态里仍是 entries 下标，进出纯函数时与显示序互相换算。
        let order = display_entry_order(&self.entries, self.object_sort);
        let ordered_keys = visible_object_keys(&self.entries, &order);
        let baseline_anchor = baseline_anchor.and_then(|index| {
            object_keys(&self.entries)
                .get(index)
                .and_then(|key| ordered_keys.iter().position(|candidate| candidate == key))
        });
        let clicked_index = match &clicked {
            ClickedEntry::Object(key) => {
                ordered_keys.iter().position(|object_key| object_key == key)
            }
            _ => None,
        };
        let intent = ObjectSelectionIntent {
            command: modifiers.platform,
            shift: modifiers.shift,
            select_all: false,
            clicked_index,
        };
        let plain_click = intent.plain_click();
        let clicked_key = match &clicked {
            ClickedEntry::Object(key) => Some(key.clone()),
            _ => None,
        };
        let (next, anchor, _) =
            apply_object_selection(intent, &ordered_keys, &baseline, baseline_anchor, clicked);
        let anchor = anchor.and_then(|index| {
            ordered_keys
                .get(index)
                .and_then(|key| object_selection_ix(&self.entries, key))
        });
        self.selected_object_keys = next;
        // 方案 A：主选永远与勾选集合一致。不带修饰键的点击是集合里唯一项；
        // ⌘/⇧ 点击取集合末项（Finder 语义）。目录行不参与对象选择，主选保持原样。
        self.selected_object_key = if plain_click {
            clicked_key.or_else(|| self.selected_object_key.clone())
        } else {
            self.selected_object_keys.last().cloned()
        };
        self.selection_anchor = anchor;
        self.object_menu_open = None;
        self.toolbar_menu = None;
        cx.notify();
    }

    pub(super) fn selection_summary(&self) -> Option<String> {
        if !self.selected_object_keys.is_empty() {
            return Some(format!("已选 {} 个文件", self.selected_object_keys.len()));
        }
        self.selected_download_directory()
            .map(|_| "已选 1 个文件夹".into())
    }

    /// ⌘A：全选当前列表中的对象（不含目录前缀）。命令面板/模态打开时忽略。
    pub(super) fn handle_select_all(
        &mut self,
        _: &SelectObjectAll,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.any_overlay_open() || self.renaming_busy {
            return;
        }
        if self.selected_bucket.is_none() {
            return;
        }
        let intent = ObjectSelectionIntent {
            command: false,
            shift: false,
            select_all: true,
            clicked_index: None,
        };
        let ordered_keys = object_keys(&self.entries);
        if ordered_keys.is_empty() {
            return;
        }
        let (next, anchor, _) = apply_object_selection(
            intent,
            &ordered_keys,
            &self.selected_object_keys,
            self.selection_anchor,
            ClickedEntry::None,
        );
        self.selected_object_keys = next;
        self.selected_object_key = self.selected_object_keys.last().cloned();
        self.selection_anchor = anchor;
        self.object_menu_open = None;
        self.toolbar_menu = None;
        cx.notify();
    }

    pub(super) fn object_keyboard_nav_blocked(&self) -> bool {
        self.palette.is_some()
            || self.account_modal.is_some()
            || self.renaming.is_some()
            || self.renaming_busy
            || self.path_input.is_some()
            || self.create_folder_input.is_some()
            || self.copy_move.is_some()
            || self.details_overlay_open
            || self.selected_bucket.is_none()
    }

    pub(super) fn handle_select_object_prev(
        &mut self,
        _: &SelectObjectPrev,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_object_selection(ObjectNavDirection::Prev, false, cx);
    }

    pub(super) fn handle_select_object_next(
        &mut self,
        _: &SelectObjectNext,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_object_selection(ObjectNavDirection::Next, false, cx);
    }

    pub(super) fn handle_select_object_prev_range(
        &mut self,
        _: &SelectObjectPrevRange,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_object_selection(ObjectNavDirection::Prev, true, cx);
    }

    pub(super) fn handle_select_object_next_range(
        &mut self,
        _: &SelectObjectNextRange,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_object_selection(ObjectNavDirection::Next, true, cx);
    }

    /// ↑↓/←→ 按当前展示顺序移动主选；⇧ 扩选。预览打开时只换对象、不扩选，并重载预览。
    /// 菜单/工具栏动作的目标集合。
    ///
    /// 菜单开着时用菜单记录的目标（见 `menu_targets_for`），否则就是普通选择集——
    /// 菜单栏、命令面板、快捷键走的都是这条回落路径。
    pub(super) fn action_target_keys(&self) -> Vec<String> {
        // 自守：不仅要求菜单开着，还要求**记录的目标里包含菜单所指的那一行**。
        // 这样即使哪条关闭路径忘了清空目标，也不会把陈旧目标当成动作对象——
        // 代价只是一次线性查找，换掉的是「删错对象」这类错误。
        if let Some(open) = self.object_menu_open.as_deref()
            && self
                .object_menu_targets
                .iter()
                .any(|candidate| candidate == open)
        {
            return self.object_menu_targets.clone();
        }
        self.selected_object_keys_vec()
    }

    pub(super) fn action_keys_in_display_order(&self) -> Vec<String> {
        let targets: std::collections::HashSet<_> = self.action_target_keys().into_iter().collect();
        visible_object_keys(
            &self.entries,
            &display_entry_order(&self.entries, self.object_sort),
        )
        .into_iter()
        .filter(|key| targets.contains(key))
        .collect()
    }

    /// 行首复选框：切换单个对象的选中态（等同 ⌘Click）。
    ///
    /// 刻意复用 `apply_object_selection`，不在复选框里另写一份「加入/移出集合」：
    /// 选择语义（主选、锚点、目录前缀不参与）只在一处定义，否则两处迟早不同步。
    pub(super) fn toggle_object_key_selection(&mut self, key: &str, cx: &mut Context<Self>) {
        self.discard_rename();
        let ordered_keys = object_keys(&self.entries);
        let Some(clicked_index) = ordered_keys.iter().position(|candidate| candidate == key) else {
            return;
        };
        let intent = ObjectSelectionIntent {
            command: true,
            shift: false,
            select_all: false,
            clicked_index: Some(clicked_index),
        };
        let (next, anchor, _) = apply_object_selection(
            intent,
            &ordered_keys,
            &self.selected_object_keys,
            self.selection_anchor,
            ClickedEntry::Object(key.to_string()),
        );
        self.selected_object_keys = next;
        self.selected_object_key = self.selected_object_keys.last().cloned();
        self.selection_anchor = anchor;
        self.object_menu_open = None;
        self.toolbar_menu = None;
        cx.notify();
    }

    pub(super) fn move_object_selection(
        &mut self,
        direction: ObjectNavDirection,
        extend: bool,
        cx: &mut Context<Self>,
    ) {
        if self.object_keyboard_nav_blocked() || self.preview_overlay_open {
            return;
        }
        let order = display_entry_order(&self.entries, self.object_sort);
        let keys = visible_object_keys(&self.entries, &order);
        if keys.is_empty() {
            return;
        }
        self.object_list_active = true;
        let display_anchor = self.selection_anchor.and_then(|index| {
            object_keys(&self.entries)
                .get(index)
                .and_then(|key| keys.iter().position(|candidate| candidate == key))
        });
        let (next, next_anchor, target) = apply_object_keyboard_nav(
            &keys,
            &self.selected_object_keys,
            self.selected_object_key.as_deref(),
            display_anchor,
            direction,
            extend,
        );
        let next_primary = keys.get(target).cloned();
        self.selected_object_keys = next;
        self.selected_object_key = next_primary;
        self.selection_anchor = next_anchor.and_then(|index| {
            keys.get(index)
                .and_then(|key| object_selection_ix(&self.entries, key))
        });
        self.object_menu_open = None;
        self.toolbar_menu = None;
        // 把新的主选滚进视野：虚拟列表只渲染可见区间，长列表里「选中了但看不见」
        // 等于没有反馈。`order` 含目录前缀，所以它的下标就是 uniform_list 的 item
        // 下标（`keys` 只含对象、不能直接用）。用 Nearest 非严格滚动：已在视野内
        // 就不动，避免方向键把列表来回拽。
        if let Some(selected) = self.selected_object_key.as_deref()
            && let Some(slot) = display_slot_of_key(&self.entries, &order, selected)
        {
            self.object_list_scroll
                .scroll_to_item(slot, ScrollStrategy::Nearest);
        }
        cx.notify();
    }
}

/// 显示顺序里某个对象 Key 的**槽位**下标（= 虚拟列表 `uniform_list` 的 item 下标）。
///
/// 必须按 `order`（含目录前缀、已应用排序与过滤）数，不能按「只含对象的 keys」
/// 数：目录前缀同样占一个槽位，用 keys 的下标当槽位会把列表滚到错位置——行数少
/// 时看不出来，长列表里越滚越偏。与 `object_selection_ix` 是同一类索引陷阱。
pub(super) fn display_slot_of_key(
    entries: &[ListingEntry],
    order: &[usize],
    key: &str,
) -> Option<usize> {
    order
        .iter()
        .position(|&ix| entries.get(ix).and_then(object_key) == Some(key))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Bounds, Modifiers, size};

    #[gpui::test]
    fn folder_checkbox_is_exclusive_and_select_all_counts_only_files(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::init(cx);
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
        cx.simulate_resize(size(px(1024.), px(680.)));
        cx.update(|w, cx| {
            view.update(cx, |v, cx| {
                v.selected_bucket = Some("bucket".into());
                v.selected_account_id = Some("test".into());
                v.entries = (0..21)
                    .map(|i| ListingEntry::CommonPrefix(format!("dir{i}/")))
                    .chain((0..48).map(|i| {
                        ListingEntry::Object(CloudObject {
                            key: format!("file{i}"),
                            size: 10,
                            mime_type: None,
                            etag: None,
                            put_time_millis: 0,
                        })
                    }))
                    .collect();
                v.objects_state = AsyncState::Idle;
                v.restore_workspace_focus(w, cx);
                cx.notify();
            });
            _ = w.draw(cx);
        });
        let checkbox = |bounds: Bounds<Pixels>| point(bounds.left() + px(7.), bounds.center().y);
        let folder = checkbox(cx.debug_bounds("directory-check-0").unwrap());
        let header = checkbox(cx.debug_bounds("file-select-all").unwrap());
        cx.simulate_click(folder, Modifiers::default());
        view.read_with(cx, |v, _| {
            assert_eq!(v.selected_object_key.as_deref(), Some("dir0/"));
            assert_eq!(v.selection_summary().as_deref(), Some("已选 1 个文件夹"));
            assert!(v.can_download_selection());
            assert!(v.action_target_keys().is_empty());
        });
        cx.simulate_click(folder, Modifiers::default());
        view.read_with(cx, |v, _| {
            assert!(v.selected_object_key.is_none(), "uncheck folder")
        });
        cx.simulate_click(folder, Modifiers::default());
        cx.simulate_click(header, Modifiers::default());
        view.read_with(cx, |v, _| {
            assert_eq!(v.selected_object_keys.len(), 48);
            assert_eq!(v.selection_summary().as_deref(), Some("已选 48 个文件"));
            assert!(
                v.action_target_keys()
                    .iter()
                    .all(|key| key.starts_with("file"))
            );
        });
        cx.simulate_click(folder, Modifiers::default());
        view.read_with(cx, |v, _| {
            assert!(v.action_target_keys().is_empty());
            assert_eq!(v.selected_object_key.as_deref(), Some("dir0/"));
        });
        cx.update(|w, cx| {
            view.update(cx, |v, cx| {
                v.entries.truncate(21);
                assert!(!v.app_menu_state(cx).can_select_all_files);
                v.handle_select_all(&SelectObjectAll, w, cx);
                assert_eq!(v.selected_object_key.as_deref(), Some("dir0/"));
                cx.notify();
            });
            _ = w.draw(cx);
        });
        cx.simulate_click(header, Modifiers::default());
        view.read_with(cx, |v, _| {
            assert_eq!(v.selected_object_key.as_deref(), Some("dir0/"))
        });
    }
}
