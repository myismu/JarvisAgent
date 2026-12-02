//! 快照与快照树模块
//!
//! 定义快照数据结构和版本树管理逻辑，支持：
//! - 线性快照链（parent_id 指针）
//! - 多分支管理（main 分支 + 代理分支）
//! - 检查点机制（定期保存完整工作区状态）
//! - 树形视图（前端展示用）

use super::patch::{Patch, PatchSummary};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

/// 单个快照，记录一次文件变更操作
#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct Snapshot {
    pub id: String,
    #[ts(optional = nullable)]
    pub parent_id: Option<String>,
    pub branch_name: String,
    pub patches: Vec<Patch>,
    #[ts(optional = nullable)]
    pub message: Option<String>,
    pub is_checkpoint: bool,
    #[ts(optional = nullable)]
    pub workspace_state: Option<WorkspaceState>,
    #[ts(optional = nullable)]
    pub agent_id: Option<String>,
    #[ts(optional = nullable)]
    pub workspace_id: Option<String>,
    #[ts(type = "number")]
    pub created_at: u64,
    pub metadata: HashMap<String, String>,
}

/// 工作区状态快照（用于检查点，记录文件哈希和大小）
#[derive(Clone, Debug, Serialize, Deserialize, Default, ts_rs::TS)]
pub struct WorkspaceState {
    pub files: HashMap<String, FileInfo>,
}

/// 文件元信息（哈希 + 大小）
#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]
pub struct FileInfo {
    pub hash: String,
    #[ts(type = "number")]
    pub size: u64,
}

/// 内存中的工作区（文件路径 -> 内容映射）
#[derive(Clone, Debug, Default, Serialize, Deserialize, ts_rs::TS)]
pub struct Workspace {
    pub files: HashMap<String, String>,
    /// 回滚时需要删除的孤儿文件路径（如 RenameFile 留下的旧路径）
    pub delete_paths: HashSet<String>,
}

/// 快照版本树，管理所有快照和分支
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotTree {
    pub nodes: HashMap<String, Snapshot>,
    pub branches: HashMap<String, Branch>,
    pub current_branch: String,
    pub current_snapshot_id: String,
    pub session_id: String,
    /// 内存中最多保留的节点数（超出时驱逐最旧的非分支头节点）
    #[serde(default = "default_max_loaded_nodes")]
    pub max_loaded_nodes: usize,
}

fn default_max_loaded_nodes() -> usize {
    200
}

/// 分支信息
#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename = "SnapshotBranch", rename_all = "camelCase")]
pub struct Branch {
    pub name: String,
    pub session_id: String,
    pub head_snapshot_id: String,
    #[ts(type = "number")]
    pub created_at: u64,
    #[ts(optional = nullable)]
    pub agent_id: Option<String>,
    pub description: String,
    pub is_active: bool,
}

/// 快照树视图（前端展示用）
#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct SnapshotTreeView {
    pub branches: Vec<BranchView>,
    pub current_branch: String,
    pub current_snapshot_id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct BranchView {
    pub name: String,
    pub description: String,
    #[ts(optional = nullable)]
    pub agent_id: Option<String>,
    pub is_active: bool,
    pub root: SnapshotNode,
}

/// 快照树节点（递归结构）
#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct SnapshotNode {
    pub id: String,
    pub branch_name: String,
    #[ts(optional = nullable)]
    pub message: Option<String>,
    #[ts(type = "number")]
    pub timestamp: u64,
    pub is_checkpoint: bool,
    #[ts(optional = nullable)]
    pub agent_id: Option<String>,
    pub children: Vec<SnapshotNode>,
}

/// 快照摘要（精简信息，用于列表展示）
#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct SnapshotSummary {
    pub id: String,
    #[ts(optional = nullable)]
    pub message: Option<String>,
    #[ts(type = "number")]
    pub timestamp: u64,
    pub is_checkpoint: bool,
    #[ts(optional = nullable)]
    pub agent_id: Option<String>,
    pub patch_count: usize,
    pub patch_summary: Vec<PatchSummary>,
}

impl Workspace {
    pub fn new() -> Self {
        Self {
            files: HashMap::new(),
            delete_paths: HashSet::new(),
        }
    }

    /// 应用单个补丁到工作区
    pub fn apply_patch(
        &mut self,
        patch: &Patch,
        session_id: &str,
    ) -> Result<(), super::patch::PatchError> {
        use super::patch::PatchError;

        let resolve_content = |inline: &str, hash: Option<&String>| -> String {
            if !inline.is_empty() {
                return inline.to_string();
            }
            hash.and_then(|h| {
                crate::core::rollback::store::load_content(session_id, h)
                    .ok()
                    .flatten()
            })
            .unwrap_or_default()
        };

        match patch {
            Patch::CreateFile { path, content } => {
                if self.files.contains_key(path) {
                    return Err(PatchError::FileAlreadyExists(path.clone()));
                }
                self.files.insert(path.clone(), content.clone());
                Ok(())
            }
            Patch::DeleteFile {
                path, content_hash, ..
            } => {
                if self.files.remove(path).is_none() {
                    if let Some(hash) = content_hash {
                        if let Ok(Some(c)) =
                            crate::core::rollback::store::load_content(session_id, hash)
                        {
                            self.files.insert(path.clone(), c);
                            self.files.remove(path);
                        }
                    }
                }
                Ok(())
            }
            Patch::UpdateFile {
                path,
                new_content,
                content_hash,
                ..
            } => {
                // 重放时以补丁记录的完整目标内容为准：即使此前用户手动改过磁盘文件
                // 或历史快照存在基线漂移，也能可靠重建到该快照对应的真实文件内容。
                let new = resolve_content(new_content, content_hash.as_ref().map(|h| &h.1));
                self.files.insert(path.clone(), new);
                Ok(())
            }
            Patch::RenameFile { old_path, new_path } => {
                let content = self
                    .files
                    .remove(old_path)
                    .ok_or_else(|| PatchError::FileNotFound(old_path.clone()))?;
                if self.files.contains_key(new_path) {
                    self.files.insert(old_path.clone(), content);
                    return Err(PatchError::FileAlreadyExists(new_path.clone()));
                }
                self.files.insert(new_path.clone(), content);
                self.delete_paths.insert(old_path.clone());
                Ok(())
            }
        }
    }

    /// 批量应用补丁
    pub fn apply_patches(
        &mut self,
        patches: &[Patch],
        session_id: &str,
    ) -> Result<(), super::patch::PatchError> {
        for patch in patches {
            self.apply_patch(patch, session_id)?;
        }
        Ok(())
    }

    /// 撤销单个补丁（用于回滚）
    pub fn undo_patch(
        &mut self,
        patch: &Patch,
        session_id: &str,
    ) -> Result<(), super::patch::PatchError> {
        let resolve_content = |inline: &str, hash: Option<&String>| -> String {
            if !inline.is_empty() {
                return inline.to_string();
            }
            hash.and_then(|h| {
                crate::core::rollback::store::load_content(session_id, h)
                    .ok()
                    .flatten()
            })
            .unwrap_or_default()
        };

        match patch {
            Patch::CreateFile { path, .. } => {
                self.files.remove(path);
                Ok(())
            }
            Patch::DeleteFile {
                path, content_hash, ..
            } => {
                if let Some(hash) = content_hash {
                    if let Ok(Some(c)) =
                        crate::core::rollback::store::load_content(session_id, hash)
                    {
                        self.files.insert(path.clone(), c);
                    }
                }
                Ok(())
            }
            Patch::UpdateFile {
                path,
                old_content,
                content_hash,
                ..
            } => {
                let old = resolve_content(old_content, content_hash.as_ref().map(|h| &h.0));
                self.files.insert(path.clone(), old.clone());
                Ok(())
            }
            Patch::RenameFile { old_path, new_path } => {
                if let Some(content) = self.files.remove(new_path) {
                    self.files.insert(old_path.clone(), content);
                    self.delete_paths.insert(new_path.clone());
                }
                Ok(())
            }
        }
    }
}

impl Snapshot {
    pub fn to_summary(&self) -> SnapshotSummary {
        SnapshotSummary {
            id: self.id.clone(),
            message: self.message.clone(),
            timestamp: self.created_at,
            is_checkpoint: self.is_checkpoint,
            agent_id: self.agent_id.clone(),
            patch_count: self.patches.len(),
            patch_summary: self.patches.iter().map(|p| p.to_summary()).collect(),
        }
    }
}

impl SnapshotTree {
    /// 创建新的快照树（自动初始化 main 分支）
    pub fn new(session_id: &str) -> Self {
        let main_branch = Branch {
            name: "main".to_string(),
            session_id: session_id.to_string(),
            head_snapshot_id: String::new(),
            created_at: current_timestamp(),
            agent_id: None,
            description: "主分支".to_string(),
            is_active: true,
        };

        let mut branches = HashMap::new();
        branches.insert("main".to_string(), main_branch);

        Self {
            nodes: HashMap::new(),
            branches,
            current_branch: "main".to_string(),
            current_snapshot_id: String::new(),
            session_id: session_id.to_string(),
            max_loaded_nodes: default_max_loaded_nodes(),
        }
    }

    /// 驱逐旧节点以控制在内存中的节点数
    pub fn trim_old_nodes(&mut self) {
        if self.nodes.len() <= self.max_loaded_nodes {
            return;
        }
        let branch_head_ids: HashSet<String> = self
            .branches
            .values()
            .map(|b| b.head_snapshot_id.clone())
            .collect();
        // 收集可驱逐的节点（非分支头，且不是当前快照的祖先链上的节点）
        let mut evictable: Vec<(String, u64)> = self
            .nodes
            .iter()
            .filter(|(id, _)| !branch_head_ids.contains(*id) && **id != self.current_snapshot_id)
            .map(|(id, s)| (id.clone(), s.created_at))
            .collect();
        evictable.sort_by_key(|(_, ts)| *ts);
        let remove_count = self.nodes.len().saturating_sub(self.max_loaded_nodes);
        for (id, _) in evictable.iter().take(remove_count) {
            self.nodes.remove(id);
        }
    }

    /// 创建新快照并追加到当前分支
    pub fn create_snapshot(
        &mut self,
        patches: Vec<Patch>,
        message: Option<String>,
        agent_id: Option<String>,
        workspace_id: Option<String>,
        is_checkpoint: bool,
        workspace_state: Option<WorkspaceState>,
    ) -> Snapshot {
        let id = generate_id();
        let parent_id = if self.current_snapshot_id.is_empty() {
            None
        } else {
            Some(self.current_snapshot_id.clone())
        };

        let snapshot = Snapshot {
            id: id.clone(),
            parent_id,
            branch_name: self.current_branch.clone(),
            patches,
            message,
            is_checkpoint,
            workspace_state,
            agent_id,
            workspace_id,
            created_at: current_timestamp(),
            metadata: HashMap::new(),
        };

        self.nodes.insert(id.clone(), snapshot.clone());
        self.trim_old_nodes();
        self.current_snapshot_id = id.clone();

        if let Some(branch) = self.branches.get_mut(&self.current_branch) {
            branch.head_snapshot_id = id;
        }

        snapshot
    }

    /// 判断是否需要创建检查点（基于补丁数量阈值）
    pub fn should_create_checkpoint(&self) -> bool {
        self.count_patches_since_last_checkpoint() >= CHECKPOINT_INTERVAL
    }

    pub fn count_patches_since_last_checkpoint(&self) -> usize {
        let mut count = 0;
        let mut current_id = Some(self.current_snapshot_id.clone());

        while let Some(id) = current_id {
            if let Some(snapshot) = self.nodes.get(&id) {
                count += snapshot.patches.len();
                if snapshot.is_checkpoint {
                    break;
                }
                current_id = snapshot.parent_id.clone();
            } else {
                break;
            }
        }

        count
    }

    /// 从指定快照创建新分支
    pub fn create_branch(
        &mut self,
        branch_name: String,
        from_snapshot_id: Option<String>,
        agent_id: Option<String>,
        description: Option<String>,
    ) -> Result<Branch, String> {
        if self.branches.contains_key(&branch_name) {
            return Err(format!("分支 '{}' 已存在", branch_name));
        }

        let head_id = from_snapshot_id.unwrap_or_else(|| self.current_snapshot_id.clone());

        let branch = Branch {
            name: branch_name.clone(),
            session_id: self.session_id.clone(),
            head_snapshot_id: head_id,
            created_at: current_timestamp(),
            agent_id,
            description: description.unwrap_or_else(|| "新分支".to_string()),
            is_active: false,
        };

        self.branches.insert(branch_name, branch.clone());
        Ok(branch)
    }

    /// 切换到指定分支
    pub fn switch_branch(&mut self, branch_name: &str) -> Result<(), String> {
        let _branch = self
            .branches
            .get(branch_name)
            .ok_or_else(|| format!("分支 '{}' 不存在", branch_name))?
            .clone();

        for b in self.branches.values_mut() {
            b.is_active = b.name == branch_name;
        }

        self.current_branch = branch_name.to_string();
        self.current_snapshot_id = _branch.head_snapshot_id.clone();

        Ok(())
    }

    /// 删除指定分支及其独占的快照节点（禁止删除 `main`）。
    ///
    /// - 若被删分支为当前活跃分支，则自动切回 `fallback_branch`（若不存在则回退到 `"main"`），
    ///   并返回 `Ok(true)` 表示需要调用方同步工作区与会话当前分支；否则返回 `Ok(false)`。
    pub fn delete_branch(
        &mut self,
        branch_name: &str,
        fallback_branch: &str,
    ) -> Result<bool, String> {
        if branch_name == "main" {
            return Err("不能删除默认根分支 main".to_string());
        }
        if !self.branches.contains_key(branch_name) {
            return Err(format!("分支 '{}' 不存在", branch_name));
        }

        // 先移除分支条目
        self.branches.remove(branch_name);

        // 收集所有剩余分支的 head 及其祖先节点，确保只清理被删分支独占的节点
        let mut reachable = std::collections::HashSet::new();
        for branch in self.branches.values() {
            let mut cur = Some(branch.head_snapshot_id.clone());
            while let Some(id) = cur {
                if !reachable.insert(id.clone()) {
                    break;
                }
                cur = self.nodes.get(&id).and_then(|n| n.parent_id.clone());
            }
        }
        self.nodes
            .retain(|id, node| node.branch_name != branch_name || reachable.contains(id));

        let switched = if self.current_branch == branch_name {
            let target = if self.branches.contains_key(fallback_branch) {
                fallback_branch.to_string()
            } else {
                "main".to_string()
            };
            self.switch_branch(&target)?;
            true
        } else {
            false
        };

        Ok(switched)
    }

    /// 生成前端展示用的树形视图
    pub fn to_view(&self) -> SnapshotTreeView {
        let branches: Vec<BranchView> = self
            .branches
            .values()
            .map(|branch| {
                if branch.head_snapshot_id.is_empty() {
                    return BranchView {
                        name: branch.name.clone(),
                        description: branch.description.clone(),
                        agent_id: branch.agent_id.clone(),
                        is_active: branch.is_active,
                        root: SnapshotNode {
                            id: String::new(),
                            branch_name: branch.name.clone(),
                            message: Some("空分支".to_string()),
                            timestamp: branch.created_at,
                            is_checkpoint: false,
                            agent_id: None,
                            children: vec![],
                        },
                    };
                }

                let root_id = self.find_root_for(&branch.head_snapshot_id);
                let root = self.build_tree_from(&root_id);
                BranchView {
                    name: branch.name.clone(),
                    description: branch.description.clone(),
                    agent_id: branch.agent_id.clone(),
                    is_active: branch.is_active,
                    root,
                }
            })
            .collect();

        SnapshotTreeView {
            branches,
            current_branch: self.current_branch.clone(),
            current_snapshot_id: self.current_snapshot_id.clone(),
        }
    }

    /// 从指定快照节点沿 parent_id 向上回溯至整棵树的根节点（带防环保护）
    fn find_root_for(&self, start_id: &str) -> String {
        let mut current = start_id.to_string();
        let mut visited = HashSet::new();
        while visited.insert(current.clone()) {
            match self.nodes.get(&current).and_then(|s| s.parent_id.as_ref()) {
                Some(parent_id) if self.nodes.contains_key(parent_id) => {
                    current = parent_id.clone();
                }
                _ => break,
            }
        }
        current
    }

    fn build_tree_from(&self, snapshot_id: &str) -> SnapshotNode {
        let snapshot = match self.nodes.get(snapshot_id) {
            Some(s) => s,
            None => {
                return SnapshotNode {
                    id: snapshot_id.to_string(),
                    branch_name: String::new(),
                    message: None,
                    timestamp: 0,
                    is_checkpoint: false,
                    agent_id: None,
                    children: vec![],
                }
            }
        };

        let children: Vec<SnapshotNode> = self
            .nodes
            .values()
            .filter(|s| s.parent_id.as_deref() == Some(snapshot_id))
            .map(|s| self.build_tree_from(&s.id))
            .collect();

        SnapshotNode {
            id: snapshot.id.clone(),
            branch_name: snapshot.branch_name.clone(),
            message: snapshot.message.clone(),
            timestamp: snapshot.created_at,
            is_checkpoint: snapshot.is_checkpoint,
            agent_id: snapshot.agent_id.clone(),
            children,
        }
    }

    /// 获取所有受保护的快照 ID（分支头节点及其祖先，GC 不可删除）
    pub fn get_protected_ids(&self) -> HashSet<String> {
        let mut protected = HashSet::new();

        for branch in self.branches.values() {
            if !branch.head_snapshot_id.is_empty() {
                protected.insert(branch.head_snapshot_id.clone());

                let mut current = Some(branch.head_snapshot_id.clone());
                while let Some(id) = current {
                    if protected.contains(&id) {
                        break;
                    }
                    protected.insert(id.clone());
                    current = self.nodes.get(&id).and_then(|s| s.parent_id.clone());
                }
            }
        }

        protected
    }
}

/// 检查点创建间隔（每 10 个补丁自动创建一次）
const CHECKPOINT_INTERVAL: usize = 10;

/// 当前时间戳（**毫秒**，Unix epoch）——全项目 DB 时间戳统一毫秒口径（v16 起）。
/// 该值会写入 Snapshot.created_at（进 snapshot_trees.tree_json）与
/// checkpoint_user_message_links.created_at，GC 的年龄计算同口径（毫秒差 ÷ 86_400_000 = 天）。
fn current_timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn generate_id() -> String {
    use uuid::Uuid;
    format!("snap_{}", &Uuid::new_v4().to_string()[..8])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn count_nodes(node: &SnapshotNode) -> usize {
        if node.id.is_empty() {
            return 0;
        }
        1 + node.children.iter().map(count_nodes).sum::<usize>()
    }

    #[test]
    fn to_view_returns_full_ancestor_chain_from_root() {
        let mut tree = SnapshotTree::new("session_test");
        let s1 = tree.create_snapshot(vec![], Some("first".to_string()), None, None, false, None);
        let s2 = tree.create_snapshot(vec![], Some("second".to_string()), None, None, false, None);
        let s3 = tree.create_snapshot(vec![], Some("third".to_string()), None, None, false, None);

        let view = tree.to_view();
        assert_eq!(view.current_snapshot_id, s3.id);
        let main_branch = view
            .branches
            .iter()
            .find(|b| b.name == "main")
            .expect("main branch should exist");

        assert_eq!(main_branch.root.id, s1.id);
        assert_eq!(count_nodes(&main_branch.root), 3);
        assert_eq!(main_branch.root.children[0].id, s2.id);
        assert_eq!(main_branch.root.children[0].children[0].id, s3.id);
    }
}
