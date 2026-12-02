<!--
# GitIssuesTab.vue — GitHub Issues 浏览、新建与一键派发给 Jarvis 闭环页

展示当前关联 GitHub 仓库的 Issues 列表（自动排除 PR），支持按状态与“指派给我”筛选、
通过内置弹窗直接新建 Issue（支持 AI 一句话起草结构化正文）、查看完整正文与讨论评论，
并提供「建分支并交给 Jarvis 解决」一键闭环（自动按规范切出 `fix/issue-<N>` / `feat/issue-<N>` 分支
并将结构化上下文注入主对话区，后续提 PR 自动追加 `Closes #<N>`）。

## Key Exports
- `GitIssuesTab`: GitHub Issues 联动开发分页组件

## Dependencies
- Internal: `@/stores/github`, `@/stores/git`, `@/composables/useProjectChatDispatch`, `@/composables/useToast`, `@/utils/commandError`, `./GitCreateIssueModal.vue`
-->
<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import { useGitHubStore } from '../../stores/github';
import { useGitStore } from '../../stores/git';
import { useProjectChatDispatch } from '../../composables/useProjectChatDispatch';
import { useInfiniteScroll } from '../../composables/useInfiniteScroll';
import { showToast } from '../../composables/useToast';
import { extractCommandErrorMessage } from '../../utils/commandError';
import type { GitHubIssueSummary } from '../../types';
import GitCreateIssueModal from './GitCreateIssueModal.vue';

const { t } = useI18n();
const github = useGitHubStore();
const git = useGitStore();
const { dispatchPromptToNewProjectChat } = useProjectChatDispatch();

const stateFilter = ref<'open' | 'closed' | 'all'>('open');
const onlyMine = ref(false);
const searchText = ref('');
const selectedNumber = ref<number | null>(null);
const dispatching = ref(false);
const localError = ref('');
const showCreateIssueModal = ref(false);
/** 左栏 Issues 列表滚动容器与底部无限加载哨兵 */
const issuesListRef = ref<HTMLElement | null>(null);
const issuesSentinelRef = ref<HTMLElement | null>(null);

const currentDetail = computed(() => github.selectedIssueDetail);

const filteredIssues = computed(() => {
  const kw = searchText.value.trim().toLowerCase();
  if (!kw) return github.issues;
  return github.issues.filter(
    (item) =>
      String(item.number).includes(kw) ||
      item.title.toLowerCase().includes(kw) ||
      item.labels.some((l) => l.name.toLowerCase().includes(kw)),
  );
});

async function fetchIssues(append = false) {
  const repoRef = github.currentRepoRef;
  if (!github.loggedIn || !repoRef) {
    github.issues = [];
    return;
  }
  if (!append) {
    localError.value = '';
  }
  try {
    const assignee = onlyMine.value ? (github.profile?.login ?? null) : null;
    await github.loadIssues(repoRef.owner, repoRef.repo, stateFilter.value, assignee, append);
  } catch (err) {
    const msg = extractCommandErrorMessage(err);
    if (append) {
      showToast(msg, 'error');
    } else {
      localError.value = msg;
    }
  }
}

useInfiniteScroll(issuesListRef, issuesSentinelRef, {
  canLoadMore: () =>
    github.loggedIn &&
    Boolean(github.currentRepoRef) &&
    github.hasMoreIssues &&
    !github.loadingIssues &&
    !github.loadingMoreIssues,
  onLoadMore: () => fetchIssues(true),
});

async function selectIssue(item: GitHubIssueSummary) {
  const repoRef = github.currentRepoRef;
  if (!repoRef) return;
  selectedNumber.value = item.number;
  try {
    await github.loadIssueDetail(repoRef.owner, repoRef.repo, item.number);
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  }
}

function buildIssuePrompt(branchUsed: string | null): string {
  const detail = currentDetail.value;
  if (!detail) return '';
  const { summary, body, comments } = detail;
  const lines = [
    `请帮我处理 GitHub Issue #${summary.number}：${summary.title}`,
  ];
  if (branchUsed) {
    lines.push(`- 当前已切换到开发分支：\`${branchUsed}\`（后续发起 PR 时将自动附带 \`Closes #${summary.number}\`）`);
  }
  if (summary.labels.length > 0) {
    lines.push(`- 标签：${summary.labels.map((l) => l.name).join('、')}`);
  }
  if (body.trim()) {
    lines.push('', '### Issue 描述', body.trim().slice(0, 3500));
  }
  if (comments.length > 0) {
    const recent = comments.slice(-4);
    lines.push('', '### 关键讨论评论');
    for (const c of recent) {
      lines.push(`- ${c.authorLogin}：${c.body.trim().slice(0, 600)}`);
    }
  }
  lines.push('', '请先定位相关代码并核实根因，给出方案或直接实现并补充对应单测验证。');
  return lines.join('\n');
}

/** 自动创建或切换到规范 Issue 开发分支，并将结构化任务提示词带入主对话区 */
async function handleDispatchToJarvis(createBranchFirst: boolean) {
  const detail = currentDetail.value;
  if (!detail || dispatching.value) return;
  const targetBranch = detail.summary.suggestedBranch;

  dispatching.value = true;
  let activeBranch: string | null = git.summary?.branch ?? null;
  try {
    if (createBranchFirst && !git.summary?.isUnborn) {
      const existingLocal = git.refs.localBranches.find((b) => b.name === targetBranch);
      if (existingLocal) {
        if (!existingLocal.isCurrent) {
          await git.checkoutBranch(targetBranch, false);
        }
        activeBranch = targetBranch;
      } else {
        await git.createBranch(targetBranch, null, true);
        activeBranch = targetBranch;
      }
      showToast(t('github.issueBranchReadyToast', { branch: targetBranch }), 'info');
    }
    await dispatchPromptToNewProjectChat(buildIssuePrompt(activeBranch), git.workingDir);
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  } finally {
    dispatching.value = false;
  }
}

async function handleOpenIssueExternal() {
  const url = currentDetail.value?.summary.htmlUrl;
  if (!url) return;
  try {
    await github.openExternalUrl(url);
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  }
}

function formatDate(iso: string): string {
  if (!iso) return '';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return '';
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${d.getMonth() + 1}/${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

function labelBadgeStyle(hexColor: string): Record<string, string> {
  const clean = hexColor.replace(/^#/, '').trim();
  if (!/^[0-9a-fA-F]{6}$/.test(clean)) return {};
  return {
    borderColor: `#${clean}66`,
    backgroundColor: `#${clean}1f`,
  };
}

function resetLocalSelection() {
  selectedNumber.value = null;
  searchText.value = '';
  localError.value = '';
  showCreateIssueModal.value = false;
}

/** 新建 Issue 成功后同步刷新列表并自动选中该条目，衔接右侧「建分支并交给 Jarvis 解决」闭环 */
async function handleIssueCreated(issue: GitHubIssueSummary) {
  showCreateIssueModal.value = false;
  searchText.value = '';
  if (stateFilter.value === 'closed') {
    stateFilter.value = 'open';
  }
  await fetchIssues();
  // 防御 GitHub 列表接口偶发读取延迟，确保新建条目立即可见并高亮
  if (!github.issues.some((item) => item.number === issue.number)) {
    github.issues = [issue, ...github.issues];
  }
  await selectIssue(issue);
}

watch(
  () => github.selectedIssueDetail,
  (detail) => {
    selectedNumber.value = detail ? detail.summary.number : null;
  },
  { immediate: true },
);

onMounted(async () => {
  try {
    await github.loadAuthState();
  } catch {
    // 忽略
  }
  const dir = git.workingDir?.trim() || null;
  if (dir && (github.activeRepoDir !== dir || !github.currentRepoRef)) {
    await github.detectRepoFromDir(dir);
  }
  if (github.loggedIn && github.currentRepoRef) {
    await fetchIssues();
    if (github.issues.length > 0 && !currentDetail.value) {
      await selectIssue(github.issues[0]);
    }
  }
});

watch([stateFilter, onlyMine], () => {
  void fetchIssues();
});

watch(
  () => [github.loggedIn, github.currentRepoRef?.fullName ?? null] as const,
  async ([loggedIn, repo], [, prevRepo]) => {
    if (repo !== prevRepo) {
      resetLocalSelection();
    }
    if (loggedIn && repo) {
      await fetchIssues();
      if (github.issues.length > 0 && !currentDetail.value) {
        await selectIssue(github.issues[0]);
      }
    }
  },
);
</script>

<template>
  <div class="git-issues-tab">
    <div v-if="!github.loggedIn" class="issues-empty-gate">
      <p>{{ t('github.issuesNeedLoginHint') }}</p>
    </div>

    <div v-else-if="!github.currentRepoRef" class="issues-empty-gate">
      <p>{{ t('github.reviewNoRepoLinked') }}</p>
    </div>

    <template v-else>
      <!-- 左栏：筛选栏与 Issue 列表 -->
      <aside class="issues-sidebar">
        <div class="issues-toolbar">
          <input
            v-model="searchText"
            type="text"
            class="issues-search"
            :placeholder="t('github.issuesSearchPlaceholder')"
          />
          <button
            type="button"
            class="icon-refresh-btn"
            :disabled="github.loadingIssues"
            :title="t('github.refreshBtn')"
            :aria-label="t('github.refreshBtn')"
            @click="fetchIssues(false)"
          >
            <svg
              viewBox="0 0 24 24"
              width="13"
              height="13"
              fill="none"
              stroke="currentColor"
              stroke-width="2"
              stroke-linecap="round"
              stroke-linejoin="round"
              aria-hidden="true"
            >
              <path d="M21 12a9 9 0 1 1-2.64-6.36" />
              <polyline points="21 3 21 9 15 9" />
            </svg>
          </button>
          <button
            type="button"
            class="new-issue-btn"
            @click="showCreateIssueModal = true"
          >
            {{ t('github.issueNewBtn') }}
          </button>
        </div>

        <div class="issues-filters">
          <div class="state-pills">
            <button
              type="button"
              class="pill-btn"
              :class="{ active: stateFilter === 'open' }"
              @click="stateFilter = 'open'"
            >
              {{ t('github.issueStateOpen') }}
            </button>
            <button
              type="button"
              class="pill-btn"
              :class="{ active: stateFilter === 'closed' }"
              @click="stateFilter = 'closed'"
            >
              {{ t('github.issueStateClosed') }}
            </button>
            <button
              type="button"
              class="pill-btn"
              :class="{ active: stateFilter === 'all' }"
              @click="stateFilter = 'all'"
            >
              {{ t('github.issueStateAll') }}
            </button>
          </div>
          <label class="mine-check">
            <input v-model="onlyMine" type="checkbox" />
            <span>{{ t('github.issuesOnlyMine') }}</span>
          </label>
        </div>

        <div ref="issuesListRef" class="issues-list">
          <div v-if="github.loadingIssues && github.issues.length === 0" class="pane-empty">
            {{ t('github.issuesLoading') }}
          </div>
          <div v-else-if="localError" class="pane-error">{{ localError }}</div>
          <div v-else-if="filteredIssues.length === 0" class="pane-empty pane-empty-col">
            <span>{{ t('github.issuesEmpty') }}</span>
            <button
              v-if="!searchText.trim()"
              type="button"
              class="new-issue-btn"
              @click="showCreateIssueModal = true"
            >
              {{ t('github.issueNewEmptyCta') }}
            </button>
          </div>
          <button
            v-for="item in filteredIssues"
            :key="item.number"
            type="button"
            class="issue-card"
            :class="{ active: selectedNumber === item.number }"
            @click="selectIssue(item)"
          >
            <div class="issue-card-top">
              <span class="issue-num">#{{ item.number }}</span>
              <span class="issue-state-dot" :class="item.state"></span>
              <span class="issue-time">{{ formatDate(item.updatedAt) }}</span>
            </div>
            <div class="issue-card-title" :title="item.title">{{ item.title }}</div>
            <div v-if="item.labels.length > 0" class="issue-labels-row">
              <span
                v-for="lb in item.labels.slice(0, 3)"
                :key="lb.name"
                class="label-chip"
                :style="labelBadgeStyle(lb.color)"
              >
                {{ lb.name }}
              </span>
            </div>
            <div class="issue-card-meta">
              <span>{{ item.authorLogin }}</span>
              <span v-if="item.commentsCount > 0">
                {{ t('github.issueCommentsCount', { count: item.commentsCount }) }}
              </span>
            </div>
          </button>
          <div
            v-if="github.hasMoreIssues || github.loadingMoreIssues"
            ref="issuesSentinelRef"
            class="infinite-sentinel"
          >
            {{
              github.loadingMoreIssues
                ? t('github.issuesLoading')
                : t('git.scrollToLoadMore')
            }}
          </div>
        </div>
      </aside>

      <!-- 右栏：Issue 完整正文、讨论评论与一键派发 -->
      <main class="issue-detail-pane">
        <div v-if="github.loadingIssueDetail" class="pane-empty">
          {{ t('github.issueLoadingDetail') }}
        </div>
        <div v-else-if="!currentDetail" class="pane-empty">
          {{ t('github.issueSelectHint') }}
        </div>
        <template v-else>
          <header class="issue-detail-header">
            <div class="detail-title-row">
              <span class="detail-num">#{{ currentDetail.summary.number }}</span>
              <h3 class="detail-title">{{ currentDetail.summary.title }}</h3>
              <button type="button" class="mini-btn" @click="handleOpenIssueExternal">
                {{ t('github.openInGitHub') }}
              </button>
            </div>
            <div class="detail-meta-row">
              <span class="detail-state-pill" :class="currentDetail.summary.state">
                {{ currentDetail.summary.state }}
              </span>
              <span>{{ currentDetail.summary.authorLogin }}</span>
              <span>{{ formatDate(currentDetail.summary.updatedAt) }}</span>
              <span class="branch-hint">
                {{ t('github.issueSuggestedBranch', { branch: currentDetail.summary.suggestedBranch }) }}
              </span>
            </div>
            <div v-if="currentDetail.summary.labels.length > 0" class="issue-labels-row">
              <span
                v-for="lb in currentDetail.summary.labels"
                :key="lb.name"
                class="label-chip"
                :style="labelBadgeStyle(lb.color)"
              >
                {{ lb.name }}
              </span>
            </div>
            <div class="dispatch-bar">
              <button
                type="button"
                class="dispatch-primary-btn"
                :disabled="dispatching || !!git.busyAction || Boolean(git.summary?.isUnborn)"
                @click="handleDispatchToJarvis(true)"
              >
                {{
                  dispatching
                    ? t('github.issueDispatching')
                    : t('github.issueDispatchWithBranchBtn', {
                        branch: currentDetail.summary.suggestedBranch,
                      })
                }}
              </button>
              <button
                type="button"
                class="mini-btn"
                :disabled="dispatching"
                @click="handleDispatchToJarvis(false)"
              >
                {{ t('github.issueSendToChatOnlyBtn') }}
              </button>
            </div>
          </header>

          <div class="issue-detail-scroll">
            <section class="issue-body-card">
              <pre v-if="currentDetail.body.trim()" class="issue-body-text">{{
                currentDetail.body
              }}</pre>
              <div v-else class="empty-body-hint">{{ t('github.issueNoBody') }}</div>
            </section>

            <section v-if="currentDetail.comments.length > 0" class="issue-comments-section">
              <div class="comments-heading">
                {{ t('github.issueCommentsCount', { count: currentDetail.comments.length }) }}
              </div>
              <div
                v-for="c in currentDetail.comments"
                :key="c.id"
                class="comment-card"
              >
                <div class="comment-head">
                  <strong>{{ c.authorLogin }}</strong>
                  <span>{{ formatDate(c.createdAt) }}</span>
                </div>
                <pre class="comment-text">{{ c.body }}</pre>
              </div>
            </section>
          </div>
        </template>
      </main>
    </template>

    <GitCreateIssueModal
      :open="showCreateIssueModal"
      @close="showCreateIssueModal = false"
      @created="handleIssueCreated"
    />
  </div>
</template>

<style scoped>
.git-issues-tab {
  display: flex;
  gap: 12px;
  flex: 1;
  min-height: 0;
  overflow: hidden;
}

.issues-empty-gate {
  flex: 1;
  display: flex;
  align-items: center;
  justify-content: center;
  color: var(--text-muted);
  font-size: 0.85rem;
}

.issues-sidebar {
  width: 310px;
  flex-shrink: 0;
  background: var(--bg-panel);
  border: 1px solid var(--glass-border-subtle);
  border-radius: var(--radius-md);
  display: flex;
  flex-direction: column;
  min-height: 0;
  overflow: hidden;
}

.issues-toolbar {
  display: flex;
  gap: 6px;
  padding: 8px;
  border-bottom: 1px solid var(--glass-border-subtle);
}

.issues-search {
  flex: 1;
  min-width: 0;
  height: 28px;
  border: 1px solid var(--glass-border);
  border-radius: var(--radius-sm);
  background: var(--surface-1);
  color: var(--text-main);
  padding: 0 8px;
  font-size: 0.76rem;
}

.issues-search:focus {
  outline: none;
  border-color: var(--accent-blue);
}

.issues-filters {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 6px 8px;
  border-bottom: 1px solid var(--glass-border-subtle);
}

.state-pills {
  display: inline-flex;
  gap: 4px;
}

.pill-btn {
  height: 22px;
  padding: 0 7px;
  border-radius: 5px;
  border: 1px solid var(--glass-border-subtle);
  background: var(--surface-1);
  color: var(--text-muted);
  font-size: 0.7rem;
  cursor: pointer;
}

.pill-btn.active {
  background: color-mix(in srgb, var(--accent-blue) 12%, transparent);
  border-color: color-mix(in srgb, var(--accent-blue) 45%, transparent);
  color: var(--accent-blue);
  font-weight: 600;
}

.mine-check {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-size: 0.71rem;
  color: var(--text-muted);
  cursor: pointer;
}

.issues-list {
  flex: 1;
  overflow-y: auto;
  padding: 6px;
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.issue-card {
  width: 100%;
  text-align: left;
  padding: 8px 9px;
  border-radius: var(--radius-sm);
  border: 1px solid transparent;
  background: transparent;
  color: var(--text-main);
  display: flex;
  flex-direction: column;
  gap: 4px;
  cursor: pointer;
}

.issue-card:hover {
  background: var(--bg-hover);
}

.issue-card.active {
  background: color-mix(in srgb, var(--accent-blue) 10%, transparent);
  border-color: color-mix(in srgb, var(--accent-blue) 42%, transparent);
}

.issue-card-top {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 0.71rem;
}

.issue-num {
  font-family: var(--font-mono);
  font-weight: 700;
  color: var(--accent-blue);
}

.issue-state-dot {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: #16a34a;
}

.issue-state-dot.closed {
  background: #9333ea;
}

.issue-time {
  margin-left: auto;
  color: var(--text-muted);
  font-family: var(--font-mono);
  font-size: 0.67rem;
}

.issue-card-title {
  font-size: 0.8rem;
  font-weight: 500;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.issue-labels-row {
  display: flex;
  flex-wrap: wrap;
  gap: 4px;
}

.label-chip {
  font-size: 0.66rem;
  padding: 1px 6px;
  border-radius: 999px;
  border: 1px solid var(--glass-border);
  background: var(--surface-1);
  color: var(--text-main);
}

.issue-card-meta {
  display: flex;
  align-items: center;
  justify-content: space-between;
  font-size: 0.7rem;
  color: var(--text-muted);
}

.issue-detail-pane {
  flex: 1;
  min-width: 0;
  background: var(--bg-panel);
  border: 1px solid var(--glass-border-subtle);
  border-radius: var(--radius-md);
  display: flex;
  flex-direction: column;
  min-height: 0;
  overflow: hidden;
}

.issue-detail-header {
  padding: 12px 14px;
  border-bottom: 1px solid var(--glass-border-subtle);
  display: flex;
  flex-direction: column;
  gap: 8px;
  flex-shrink: 0;
}

.detail-title-row {
  display: flex;
  align-items: center;
  gap: 8px;
}

.detail-num {
  font-family: var(--font-mono);
  font-weight: 700;
  color: var(--accent-blue);
  font-size: 0.9rem;
}

.detail-title {
  margin: 0;
  flex: 1;
  font-size: 0.94rem;
  font-weight: 600;
}

.detail-meta-row {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
  font-size: 0.75rem;
  color: var(--text-muted);
}

.detail-state-pill {
  padding: 1px 7px;
  border-radius: 999px;
  font-size: 0.68rem;
  font-weight: 600;
  text-transform: uppercase;
  background: rgba(22, 163, 74, 0.14);
  color: #15803d;
}

.detail-state-pill.closed {
  background: rgba(147, 51, 234, 0.14);
  color: #7e22ce;
}

.branch-hint {
  font-family: var(--font-mono);
  font-size: 0.72rem;
  padding: 1px 6px;
  border-radius: 4px;
  background: var(--surface-1);
  border: 1px solid var(--glass-border-subtle);
}

.dispatch-bar {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
  padding-top: 2px;
}

.dispatch-primary-btn {
  height: 30px;
  padding: 0 12px;
  border: none;
  border-radius: var(--radius-sm);
  background: var(--btn-primary-bg);
  color: var(--btn-primary-fg);
  font-size: 0.78rem;
  font-weight: 600;
  cursor: pointer;
}

.dispatch-primary-btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

.issue-detail-scroll {
  flex: 1;
  overflow-y: auto;
  padding: 14px;
  display: flex;
  flex-direction: column;
  gap: 14px;
}

.issue-body-card {
  padding: 12px;
  border-radius: var(--radius-sm);
  background: var(--surface-1);
  border: 1px solid var(--glass-border-subtle);
}

.issue-body-text,
.comment-text {
  margin: 0;
  white-space: pre-wrap;
  word-break: break-word;
  font-family: inherit;
  font-size: 0.8rem;
  line-height: 1.6;
  color: var(--text-main);
}

.empty-body-hint {
  font-size: 0.78rem;
  color: var(--text-muted);
}

.issue-comments-section {
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.comments-heading {
  font-size: 0.76rem;
  font-weight: 600;
  color: var(--text-muted);
}

.comment-card {
  padding: 10px 12px;
  border-radius: var(--radius-sm);
  background: var(--surface-1);
  border: 1px solid var(--glass-border-subtle);
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.comment-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  font-size: 0.74rem;
  color: var(--text-muted);
}

.mini-btn {
  height: 28px;
  padding: 0 10px;
  border-radius: 6px;
  border: 1px solid var(--glass-border);
  background: var(--bg-panel);
  color: var(--text-main);
  font-size: 0.75rem;
  cursor: pointer;
  white-space: nowrap;
}

.mini-btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

.icon-refresh-btn {
  width: 28px;
  height: 28px;
  padding: 0;
  flex-shrink: 0;
  border-radius: 6px;
  border: 1px solid var(--glass-border);
  background: var(--bg-panel);
  color: var(--text-muted);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
}

.icon-refresh-btn:hover:not(:disabled) {
  color: var(--text-main);
  background: var(--bg-hover);
}

.icon-refresh-btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

.new-issue-btn {
  height: 28px;
  padding: 0 10px;
  flex-shrink: 0;
  border-radius: 6px;
  border: none;
  background: var(--btn-primary-bg);
  color: var(--btn-primary-fg);
  font-size: 0.74rem;
  font-weight: 600;
  cursor: pointer;
  white-space: nowrap;
}

.new-issue-btn:hover {
  opacity: 0.92;
}

.pane-empty {
  flex: 1;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 20px;
  color: var(--text-muted);
  font-size: 0.8rem;
  text-align: center;
}

.pane-empty-col {
  flex-direction: column;
  gap: 10px;
}

.pane-error {
  padding: 12px;
  color: #b91c1c;
  font-size: 0.76rem;
}

.infinite-sentinel {
  padding: 10px 8px;
  text-align: center;
  font-size: 0.71rem;
  color: var(--text-faint);
}
</style>
