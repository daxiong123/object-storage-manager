//! 空间（Bucket）按账号懒加载 / 重试 / 跨账号切换，以及命令面板的动态桶跳转命令。
//!
//! 侧栏是手风琴树（`AccountNode`）：每个账号独立维护展开与空间缓存；同时保留
//! `buckets` / `buckets_state` 作为**当前活动账号**的镜像（对象操作、上传、复制移动
//! 等旧调用方读它）。

use super::*;

impl WorkspaceView {
    pub(super) fn node_mut(&mut self, account_id: &str) -> &mut AccountNode {
        self.account_nodes
            .entry(account_id.to_string())
            .or_default()
    }

    /// 把节点缓存镜像到活动账号字段（切换活动账号时调用）。
    fn sync_active_from_node(&mut self, account_id: &str) {
        if let Some(node) = self.account_nodes.get(account_id) {
            let direct = self.selected_bucket.as_deref().and_then(|name| {
                self.buckets
                    .iter()
                    .find(|bucket| bucket.name == name)
                    .cloned()
            });
            self.buckets = node.buckets.clone();
            if let Some(bucket) = direct
                && !self.buckets.iter().any(|item| item.name == bucket.name)
            {
                self.buckets.push(bucket);
            }
            self.buckets_state = node.state.clone();
        }
    }

    /// 展开账号（首次展开触发懒加载；已缓存则直接镜像到活动字段）。
    pub(super) fn ensure_node_expanded(&mut self, account_id: &str, cx: &mut Context<Self>) {
        let (expanded, loaded) = {
            let node = self.node_mut(account_id);
            node.expanded = true;
            (node.expanded, node.loaded)
        };
        let _ = expanded;
        if loaded {
            if self.selected_account_id.as_deref() == Some(account_id) {
                self.sync_active_from_node(account_id);
            }
            cx.notify();
            return;
        }
        self.start_account_bucket_load(account_id, cx);
    }

    /// 单击账号头：展开/收起（延迟到双击间隔之后提交，避免双击编辑时先展开）。
    pub(super) fn handle_account_head_click(
        &mut self,
        account_id: &str,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.account_click_gen = self.account_click_gen.wrapping_add(1);
        let generation = self.account_click_gen;
        if event.is_keyboard() {
            self.toggle_account_expanded(account_id, cx);
            return;
        }
        if row_activation(event.click_count(), false) {
            self.edit_account_by_id(account_id, window, cx);
            return;
        }
        let account_id = account_id.to_string();
        let delay = object_storage_macos::double_click_interval();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            this.update(cx, |this, cx| {
                if this.account_click_gen == generation {
                    this.toggle_account_expanded(&account_id, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// 展开/收起账号节点；首次展开懒加载其空间列表。
    pub(super) fn toggle_account_expanded(&mut self, account_id: &str, cx: &mut Context<Self>) {
        let expanded = {
            let node = self.node_mut(account_id);
            node.expanded = !node.expanded;
            node.expanded
        };
        if expanded {
            self.ensure_node_expanded(account_id, cx);
        } else {
            cx.notify();
        }
    }

    /// 账号头「重试」：强制重新加载该账号的空间。
    pub(super) fn retry_account_buckets(&mut self, account_id: &str, cx: &mut Context<Self>) {
        self.start_account_bucket_load(account_id, cx);
    }

    /// 活动账号空间加载（⌘R 等旧调用点）。
    pub(super) fn start_bucket_load(&mut self, cx: &mut Context<Self>) {
        let Some(account_id) = self.selected_account_id.clone() else {
            return;
        };
        self.start_account_bucket_load(&account_id, cx);
    }

    /// 懒加载指定账号的空间列表（每请求一个自增代号，结果核对后写回节点）。
    pub(super) fn start_account_bucket_load(&mut self, account_id: &str, cx: &mut Context<Self>) {
        self.account_load_seq += 1;
        let generation = self.account_load_seq;
        {
            let node = self.node_mut(account_id);
            node.expanded = true;
            node.state = AsyncState::Loading;
            node.loaded = true;
        }
        if self.selected_account_id.as_deref() == Some(account_id) {
            self.buckets_state = AsyncState::Loading;
        }
        cx.notify();

        let account_id = account_id.to_string();
        let services = Arc::clone(&self.services);
        cx.spawn(async move |this, cx| {
            let load_id = account_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move { services.list_buckets(&load_id) })
                .await;
            this.update(cx, |this, cx| {
                let Some(node) = this.account_nodes.get_mut(&account_id) else {
                    return; // 账号已被删除
                };
                if node.state != AsyncState::Loading {
                    return;
                }
                match result {
                    Ok(buckets) => {
                        node.buckets = buckets;
                        node.state = AsyncState::Idle;
                        node.loaded = true;
                    }
                    Err(e) => {
                        node.state = AsyncState::Failed(e.to_string());
                        node.loaded = false;
                    }
                }
                let _ = generation;
                if this.selected_account_id.as_deref() == Some(account_id.as_str()) {
                    this.sync_active_from_node(&account_id);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 跨账号选中空间：先把该账号设为活动并同步其缓存，再走原有跳桶逻辑。
    pub(super) fn select_bucket_in_account(
        &mut self,
        account_id: &str,
        bucket: &str,
        cx: &mut Context<Self>,
    ) {
        if self.selected_account_id.as_deref() != Some(account_id) {
            self.selected_account_id = Some(account_id.to_string());
            self.selected_bucket = None;
            self.clear_object_selection();
            self.sync_active_from_node(account_id);
        }
        let already = self.selected_bucket.as_deref() == Some(bucket);
        self.select_bucket(bucket, cx);
        if already {
            cx.notify();
        }
    }

    /// 选中活跃账号（Rail 点击）：展开并按需懒加载其空间。
    pub(super) fn select_account(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.selected_account_id.as_deref() != Some(id) {
            self.selected_account_id = Some(id.to_string());
            self.buckets.clear();
            self.buckets_state = AsyncState::Loading;
            self.clear_bucket_selection();
            self.sync_active_from_node(id);
        }
        self.ensure_node_expanded(id, cx);
        cx.notify();
    }

    /// 选中桶并从根目录开始加载对象。重复点击同一桶不重复请求。
    pub(super) fn select_bucket(&mut self, name: &str, cx: &mut Context<Self>) {
        if self.selected_bucket.as_deref() == Some(name) {
            return;
        }
        self.selected_bucket = Some(name.to_string());
        self.current_prefix = None;
        // 跳桶清除导航历史和已提交搜索。
        self.nav_back.clear();
        self.nav_forward.clear();
        self.reset_prefix_search();
        self.reload_objects(cx);
    }

    /// 清空对象区（切换账号/桶时）。
    pub(super) fn clear_bucket_selection(&mut self) {
        self.upload_sync.reset();
        self.entries.clear();
        self.objects_state = AsyncState::Idle;
        self.loading_more = false;
        self.next_marker = None;
        self.current_prefix = None;
        // 换账号后旧账号的桶名不能留下：否则工具栏/上传/删除会用「新账号 + 旧桶名」发请求。
        self.selected_bucket = None;
        self.object_gen += 1;
        self.nav_back.clear();
        self.nav_forward.clear();
        self.clear_object_selection();
        self.reset_prefix_search();
        self.download_message = None;
    }

    /// 「跳转到 Bucket」动态命令：所有已加载账号下的空间各一条，点击跨账号切换。
    pub(super) fn bucket_jump_commands(&self, cx: &Context<Self>) -> Vec<PaletteCommand> {
        let weak = cx.weak_entity();
        let mut commands = Vec::new();
        for account in &self.accounts {
            let Some(node) = self.account_nodes.get(&account.id) else {
                continue;
            };
            for bucket in &node.buckets {
                let account_id = account.id.clone();
                let name = bucket.name.clone();
                let weak = weak.clone();
                commands.push(
                    PaletteCommand::handler(
                        format!("跳转：{name}"),
                        move |_window: &mut gpui::Window, cx: &mut gpui::App| {
                            let _ = weak.update(cx, |this, cx| {
                                this.select_bucket_in_account(&account_id, &name, cx);
                            });
                        },
                    )
                    .keywords(&["空间", "bucket", "jump", "跳转"]),
                );
            }
        }
        commands
    }

    /// 命令面板「跳转：Bucket」入口（等价于侧栏点击：换桶 + 清对象区）。
    pub(super) fn handle_select_bucket_by_name(
        &mut self,
        action: &SelectBucketByName,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_bucket(&action.0, cx);
    }
}
