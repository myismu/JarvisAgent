<!--
# GitReviewTab.vue — GitHub Pull Request 代码审查与 AI 审查工作台

对标主流 AI Coding IDE 的三栏代码审查体验：
- 左栏：粘贴 PR 链接直达 + 当前仓库内「全部 / 我创建的 / 待我审查」三视角 PR 列表；
- 中栏：PR 标题/分支流向/正文折叠、改动文件列表与复用的 `GitDiffViewer` 逐文件 Diff；
- 右栏：主模型深度 AI 代码审查卡片（严重缺陷 / 潜在风险 / 改进建议），支持勾选纳入 GitHub 评审回写或一键带入主对话区让 Jarvis 修复（跨仓库 PR 自动禁用带回对话，防工作区串台）。

## Key Exports
- `GitReviewTab`: PR 代码审查分页组件

## Dependencies
- Internal: `@/stores/github`, `@/stores/git`, `@/composables/useProjectChatDispatch`, `@/composables/useToast`, `@/utils/commandError`, `./GitDiffViewer.vue`
-->
<script setup lang="ts">
import { computed, nextTick, onMounted, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import { useGitHubStore } from '../../stores/github';
import { useGitStore } from '../../stores/git';
import { useProjectChatDispatch } from '../../composables/useProjectChatDispatch';
import { useInfiniteScroll } from '../../composables/useInfiniteScroll';
import { showToast } from '../../composables/useToast';
import { extractCommandErrorMessage } from '../../utils/commandError';
import StreamingMarkdown from '../common/StreamingMarkdown.vue';
import GitDiffViewer from './GitDiffViewer.vue';
import type {
  AiReviewFinding,
  GitDiffResponse,
  GitHubInlineReviewComment,
  GitHubPrFile,
  GitHubPrSummary,
} from '../../types';

const props = defineProps<{
  initialPr?: { owner: string; repo: string; number: number } | null;
}>();

const { t } = useI18n();
const github = useGitHubStore();
const git = useGitStore();
const { dispatchPromptToNewProjectChat } = useProjectChatDispatch();

type PrScope = 'repo' | 'created' | 'review_requested';

/** 当前仓库内的 PR 筛选视角，默认展示当前仓库全部开放中 PR */
const scope = ref<PrScope>('repo');
const prUrlInput = ref('');
const selectedPrKey = ref<string | null>(null);
const selectedFile = ref<GitHubPrFile | null>(null);
const showPrBody = ref(false);
/** 右栏双分页：AI 审查发现 vs 评审讨论时间线（各自独占 100% 滚动区，避免窄栏堆叠挤压） */
const rightPaneTab = ref<'ai' | 'discussion'>('ai');
/** 底部评审提交抽屉是否展开（默认紧凑收起，将阅读高度还给上方列表） */
const composerExpanded = ref(false);
const discussionScrollRef = ref<HTMLElement | null>(null);
/** 左栏 PR 列表滚动容器与底部无限加载哨兵 */
const prListScrollRef = ref<HTMLElement | null>(null);
const prListSentinelRef = ref<HTMLElement | null>(null);
const focusPrompt = ref('');
const selectedFindingIndices = ref<Set<number>>(new Set());
const reviewEvent = ref<'COMMENT' | 'APPROVE' | 'REQUEST_CHANGES'>('COMMENT');
const reviewBody = ref('');
const localError = ref('');

const formattedCountdown = computed(() => {
  const secs = github.remainingSecs;
  const m = Math.floor(secs / 60);
  const s = secs % 60;
  return `${String(m).padStart(2, '0')}:${String(s).padStart(2, '0')}`;
});

const currentDetail = computed(() => github.selectedPrDetail);

/** 判断当前正在审查的 PR 是否为登录账号本人发起（GitHub 禁止对自己 PR 执行 Approve / Request Changes） */
const isOwnPr = computed(() => {
  const author = currentDetail.value?.summary.authorLogin?.trim().toLowerCase();
  const me = github.profile?.login?.trim().toLowerCase();
  return Boolean(author && me && author === me);
});

/**
 * 判断当前正在查看的 PR 是否来自非当前本地项目的外部仓库（例如通过顶部“粘贴链接直达”打开）。
 * GitHub 仓库名不区分大小写，因此统一转小写比对，用于展示外部来源提示并拦截跨仓库“交给 Jarvis 修复”。
 */
const isCrossRepoPr = computed(() => {
  const prRepo = currentDetail.value?.summary.repoFullName?.trim().toLowerCase();
  if (!prRepo) return false;
  const currentRepo = github.currentRepoRef?.fullName?.trim().toLowerCase();
  return !currentRepo || prRepo !== currentRepo;
});

watch(
  isOwnPr,
  (own) => {
    if (own && reviewEvent.value !== 'COMMENT') {
      reviewEvent.value = 'COMMENT';
    }
  },
  { immediate: true },
);

/** 将 PR 文件补丁适配为通用 GitDiffViewer 所需的 GitDiffResponse 结构 */
const activeFileDiff = computed<GitDiffResponse | null>(() => {
  const file = selectedFile.value;
  if (!file) return null;
  const isBinary = !file.patch && file.additions === 0 && file.deletions === 0;
  return {
    path: file.filename,
    diff: file.patch,
    additions: file.additions,
    deletions: file.deletions,
    isBinary,
    truncated: false,
  };
});

/** 按时间升序合并当前 PR 的普通评论、评审总评与行内批注，供「评审讨论」独立时间线展示 */
const allDiscussionItems = computed(() => {
  const detail = currentDetail.value;
  if (!detail) return [];
  return [...detail.comments, ...detail.reviewComments].sort((a, b) =>
    a.createdAt.localeCompare(b.createdAt),
  );
});

/** 统计每个文件命中的 AI 审查发现数量，供文件列表展示徽标 */
const findingsCountByFile = computed<Record<string, number>>(() => {
  const counts: Record<string, number> = {};
  for (const f of github.aiReviewResult?.findings ?? []) {
    if (f.file) {
      counts[f.file] = (counts[f.file] ?? 0) + 1;
    }
  }
  return counts;
});

function prKeyOf(repoFullName: string, number: number): string {
  return `${repoFullName}#${number}`;
}

function parseOwnerRepo(fullName: string): { owner: string; repo: string } | null {
  const idx = fullName.indexOf('/');
  if (idx <= 0 || idx === fullName.length - 1) return null;
  return { owner: fullName.slice(0, idx), repo: fullName.slice(idx + 1) };
}

function parsePrUrl(raw: string): { owner: string; repo: string; number: number } | null {
  const trimmed = raw.trim();
  const match = /^https?:\/\/github\.com\/([A-Za-z0-9._-]+)\/([A-Za-z0-9._-]+)\/pull\/(\d+)/i.exec(
    trimmed,
  );
  if (!match) return null;
  const num = Number(match[3]);
  if (!Number.isInteger(num) || num <= 0) return null;
  return { owner: match[1], repo: match[2], number: num };
}

async function fetchPrList(append = false) {
  if (!github.loggedIn) return;
  const repoFullName = github.currentRepoRef?.fullName?.trim() ?? '';
  // 严格收口为当前仓库视角：未关联 GitHub 远程仓库时直接清空列表，不发起任何跨仓库检索
  if (!repoFullName) {
    github.prs = [];
    github.prsPage = 0;
    github.hasMorePrs = false;
    return;
  }
  if (!append) {
    localError.value = '';
  }
  try {
    await github.loadPrs(scope.value, repoFullName, append);
  } catch (err) {
    const msg = extractCommandErrorMessage(err);
    if (append) {
      showToast(msg, 'error');
    } else {
      localError.value = msg;
    }
  }
}

useInfiniteScroll(prListScrollRef, prListSentinelRef, {
  canLoadMore: () =>
    github.loggedIn &&
    Boolean(github.currentRepoRef) &&
    github.hasMorePrs &&
    !github.loadingPrs &&
    !github.loadingMorePrs,
  onLoadMore: () => fetchPrList(true),
});

function resetLocalSelection() {
  selectedPrKey.value = null;
  selectedFile.value = null;
  selectedFindingIndices.value = new Set();
  reviewBody.value = '';
  showPrBody.value = false;
  rightPaneTab.value = 'ai';
  composerExpanded.value = false;
  localError.value = '';
}

async function openPrByCoords(owner: string, repo: string, number: number) {
  selectedPrKey.value = prKeyOf(`${owner}/${repo}`, number);
  selectedFile.value = null;
  selectedFindingIndices.value = new Set();
  reviewBody.value = '';
  localError.value = '';
  try {
    await github.loadPrDetail(owner, repo, number);
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  }
}

async function selectPrItem(item: GitHubPrSummary) {
  const parsed = parseOwnerRepo(item.repoFullName);
  if (!parsed) return;
  await openPrByCoords(parsed.owner, parsed.repo, item.number);
}

async function handleOpenPrByUrl() {
  const parsed = parsePrUrl(prUrlInput.value);
  if (!parsed) {
    showToast(t('github.reviewInvalidPrUrl'), 'error');
    return;
  }
  prUrlInput.value = '';
  await openPrByCoords(parsed.owner, parsed.repo, parsed.number);
}

async function switchScope(next: PrScope) {
  scope.value = next;
  await fetchPrList();
}

async function handleRunAiReview() {
  const detail = currentDetail.value;
  if (!detail || github.reviewingPr) return;
  const parsed = parseOwnerRepo(detail.summary.repoFullName);
  if (!parsed) return;
  rightPaneTab.value = 'ai';
  try {
    const res = await github.runAiReviewPr(
      parsed.owner,
      parsed.repo,
      detail.summary.number,
      focusPrompt.value.trim() || null,
    );
    // 若审查期间用户已切换 PR 或切换项目，丢弃过期结果的局部状态回填
    if (github.aiReviewResult !== res) return;
    // 默认勾选严重缺陷与潜在风险，改进建议由用户按需勾选
    const nextSelected = new Set<number>();
    res.findings.forEach((f, idx) => {
      if (f.severity === 'critical' || f.severity === 'warning') {
        nextSelected.add(idx);
      }
    });
    selectedFindingIndices.value = nextSelected;
    if (!reviewBody.value.trim() && res.summary) {
      reviewBody.value = res.summary;
    }
    showToast(t('github.reviewAiDoneToast', { count: res.findings.length }), 'info');
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  }
}

function toggleFindingSelection(idx: number) {
  const next = new Set(selectedFindingIndices.value);
  if (next.has(idx)) next.delete(idx);
  else next.add(idx);
  selectedFindingIndices.value = next;
}

function jumpToFilePath(filePath: string) {
  const files = currentDetail.value?.files ?? [];
  const match = files.find((f) => f.filename === filePath);
  if (match) {
    selectedFile.value = match;
  }
}

function jumpToFindingFile(finding: AiReviewFinding) {
  jumpToFilePath(finding.file);
}

async function handleSubmitReview() {
  const detail = currentDetail.value;
  if (!detail || github.busyAction === 'submitPrReview') return;
  const parsed = parseOwnerRepo(detail.summary.repoFullName);
  if (!parsed) return;

  const findings = github.aiReviewResult?.findings ?? [];
  const inlineComments: GitHubInlineReviewComment[] = [];
  selectedFindingIndices.value.forEach((idx) => {
    const f = findings[idx];
    if (!f) return;
    const sevLabel =
      f.severity === 'critical'
        ? '[严重缺陷]'
        : f.severity === 'warning'
          ? '[潜在风险]'
          : '[改进建议]';
    const text = [
      `${sevLabel} **${f.title}**`,
      f.explanation,
      f.suggestedFix ? `建议修复：${f.suggestedFix}` : '',
    ]
      .filter(Boolean)
      .join('\n\n');
    inlineComments.push({
      path: f.file,
      line: f.line ?? 0,
      body: text,
    });
  });

  try {
    await github.submitPrReview(
      parsed.owner,
      parsed.repo,
      detail.summary.number,
      reviewEvent.value,
      reviewBody.value.trim(),
      inlineComments,
    );
    showToast(t('github.reviewSubmittedToast'), 'info');
    reviewBody.value = '';
    selectedFindingIndices.value = new Set();
    // 刷新 PR 详情后收起提交抽屉并切到「评审讨论」滚至底部，立即展示刚提交的总评与行内批注
    const latest = await github.loadPrDetail(parsed.owner, parsed.repo, detail.summary.number);
    composerExpanded.value = false;
    rightPaneTab.value = 'discussion';
    await nextTick();
    if (discussionScrollRef.value) {
      discussionScrollRef.value.scrollTop = discussionScrollRef.value.scrollHeight;
    }
    if (selectedFile.value) {
      selectedFile.value =
        latest.files.find((f) => f.filename === selectedFile.value?.filename) ??
        latest.files[0] ??
        null;
    }
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  }
}

/** 将某条 AI 审查发现带入当前项目下的新对话，交由 Jarvis 在干净上下文中修复 */
async function sendFindingToJarvis(finding: AiReviewFinding) {
  const detail = currentDetail.value;
  // 跨仓库防串台守卫：避免把外部仓库 PR 的文件路径和修改指令派发到当前本地项目目录
  if (isCrossRepoPr.value) {
    showToast(
      t('github.reviewCrossRepoFixDisabledHint', {
        repo: detail?.summary.repoFullName ?? '',
      }),
      'info',
    );
    return;
  }
  const loc = finding.line ? `${finding.file}:${finding.line}` : finding.file;
  const lines = [
    detail
      ? `请帮我修复 PR #${detail.summary.number}（${detail.summary.title}，分支 ${detail.summary.headBranch} -> ${detail.summary.baseBranch}）中发现的代码问题：`
      : '请帮我修复以下代码审查发现的问题：',
    `- 位置：\`${loc}\``,
    `- 问题：${finding.title}`,
    `- 原因：${finding.explanation}`,
  ];
  if (finding.suggestedFix) {
    lines.push(`- 建议修复思路：${finding.suggestedFix}`);
  }
  lines.push('', '请先阅读对应文件上下文，确认根因后进行优雅修复并运行相关测试验证。');
  await dispatchPromptToNewProjectChat(lines.join('\n'), git.workingDir);
}

async function handleOpenCurrentPrExternal() {
  const url = currentDetail.value?.summary.htmlUrl;
  if (!url) return;
  try {
    await github.openExternalUrl(url);
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  }
}

async function handleStartLogin() {
  localError.value = '';
  try {
    await github.startDeviceLogin(true);
  } catch (err) {
    localError.value = extractCommandErrorMessage(err);
  }
}

async function handleCopyCode() {
  const code = github.pendingFlow?.userCode;
  if (!code) return;
  try {
    await navigator.clipboard.writeText(code);
    showToast(t('github.codeCopied'), 'info');
  } catch {
    // 忽略
  }
}

async function handleOpenVerifyPage() {
  const url = github.pendingFlow?.verificationUri;
  if (!url) return;
  try {
    await github.openExternalUrl(url);
  } catch (err) {
    localError.value = extractCommandErrorMessage(err);
  }
}

function severityLabel(sev: AiReviewFinding['severity']): string {
  if (sev === 'critical') return t('github.reviewSevCritical');
  if (sev === 'warning') return t('github.reviewSevWarning');
  return t('github.reviewSevSuggestion');
}

function formatDate(iso: string): string {
  if (!iso) return '';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return '';
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${d.getMonth() + 1}/${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

// 将中栏选中文件与全局 Store 的当前 PR 详情保持严格一致：
// 详情清空（切项目/退出登录）时同步清零；同仓库切回审查页时自动选中首个改动文件
watch(
  () => github.selectedPrDetail,
  (detail) => {
    if (!detail) {
      selectedPrKey.value = null;
      selectedFile.value = null;
      selectedFindingIndices.value = new Set();
      return;
    }
    selectedPrKey.value = prKeyOf(detail.summary.repoFullName, detail.summary.number);
    const stillMatched = selectedFile.value
      ? (detail.files.find((f) => f.filename === selectedFile.value?.filename) ?? null)
      : null;
    selectedFile.value = stillMatched ?? detail.files[0] ?? null;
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
  scope.value = 'repo';
  if (github.loggedIn) {
    await fetchPrList();
    if (props.initialPr) {
      await openPrByCoords(props.initialPr.owner, props.initialPr.repo, props.initialPr.number);
    } else if (github.prs.length > 0 && !currentDetail.value) {
      await selectPrItem(github.prs[0]);
    }
  }
});

watch(
  () => github.currentRepoRef?.fullName ?? null,
  async (nextRepo, prevRepo) => {
    if (nextRepo === prevRepo) return;
    resetLocalSelection();
    scope.value = 'repo';
    if (!github.loggedIn) return;
    await fetchPrList();
    if (github.prs.length > 0 && !currentDetail.value) {
      await selectPrItem(github.prs[0]);
    }
  },
);

watch(
  () => props.initialPr,
  (target) => {
    if (target && github.loggedIn) {
      void openPrByCoords(target.owner, target.repo, target.number);
    }
  },
);

watch(
  () => github.loggedIn,
  (loggedIn) => {
    if (loggedIn) {
      void fetchPrList();
    } else {
      resetLocalSelection();
    }
  },
);
</script>

<template>
  <div class="git-review-tab">
    <!-- 未登录拦截引导 -->
    <div v-if="!github.loggedIn" class="review-login-gate">
      <div class="login-gate-card">
        <h3>{{ t('github.reviewLoginTitle') }}</h3>
        <p class="gate-desc">{{ t('github.reviewLoginDesc') }}</p>
        <div v-if="github.pendingFlow" class="inline-device-box">
          <div class="code-line">
            <span class="user-code">{{ github.pendingFlow.userCode }}</span>
            <button type="button" class="mini-btn" @click="handleCopyCode">
              {{ t('github.copyCodeBtn') }}
            </button>
            <button type="button" class="mini-btn primary" @click="handleOpenVerifyPage">
              {{ t('github.openVerifyPageBtn') }}
            </button>
          </div>
          <div class="code-footer">
            <span>{{ t('github.waitingAuthorize', { time: formattedCountdown }) }}</span>
            <button type="button" class="mini-btn" @click="github.cancelDeviceLogin()">
              {{ t('settings.actions.cancel') }}
            </button>
          </div>
        </div>
        <button
          v-else
          type="button"
          class="mini-btn primary"
          :disabled="!!github.busyAction"
          @click="handleStartLogin"
        >
          {{
            github.busyAction === 'startLogin'
              ? t('github.startingLogin')
              : t('github.loginBtn')
          }}
        </button>
        <p v-if="localError" class="gate-error">{{ localError }}</p>
      </div>
    </div>

    <!-- 已登录：三栏 PR 代码审查工作台 -->
    <template v-else>
      <!-- 左栏：链接直达 + 三视角 PR 列表 -->
      <aside class="review-sidebar">
        <div class="pr-url-box">
          <input
            v-model="prUrlInput"
            type="text"
            class="pr-url-input"
            :placeholder="t('github.reviewUrlPlaceholder')"
            @keydown.enter.prevent="handleOpenPrByUrl"
          />
          <button
            type="button"
            class="mini-btn"
            :disabled="!prUrlInput.trim()"
            @click="handleOpenPrByUrl"
          >
            {{ t('github.reviewOpenBtn') }}
          </button>
        </div>

        <div class="scope-bar">
          <button
            type="button"
            class="scope-pill"
            :class="{ active: scope === 'repo' }"
            :disabled="!github.currentRepoRef"
            :title="
              github.currentRepoRef
                ? github.currentRepoRef.fullName
                : t('github.reviewNoRepoLinked')
            "
            @click="switchScope('repo')"
          >
            {{ t('github.reviewScopeRepo') }}
          </button>
          <button
            type="button"
            class="scope-pill"
            :class="{ active: scope === 'created' }"
            :disabled="!github.currentRepoRef"
            :title="
              github.currentRepoRef
                ? github.currentRepoRef.fullName
                : t('github.reviewNoRepoLinked')
            "
            @click="switchScope('created')"
          >
            {{ t('github.reviewScopeCreated') }}
          </button>
          <button
            type="button"
            class="scope-pill"
            :class="{ active: scope === 'review_requested' }"
            :disabled="!github.currentRepoRef"
            :title="
              github.currentRepoRef
                ? github.currentRepoRef.fullName
                : t('github.reviewNoRepoLinked')
            "
            @click="switchScope('review_requested')"
          >
            {{ t('github.reviewScopeAssigned') }}
          </button>
          <button
            type="button"
            class="scope-refresh-btn"
            :disabled="!github.currentRepoRef || github.loadingPrs"
            :title="
              github.currentRepoRef
                ? t('github.refreshBtn')
                : t('github.reviewNoRepoLinked')
            "
            :aria-label="t('github.refreshBtn')"
            @click="fetchPrList(false)"
          >
            <svg viewBox="0 0 24 24" width="12" height="12" stroke="currentColor" stroke-width="2.1" fill="none" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <polyline points="23 4 23 10 17 10"></polyline>
              <path d="M20.49 15a9 9 0 1 1-2.12-9.36L23 10"></path>
            </svg>
          </button>
        </div>

        <div ref="prListScrollRef" class="pr-list-scroll">
          <div v-if="!github.currentRepoRef" class="pane-empty">
            {{ t('github.reviewNoRepoLinked') }}
          </div>
          <div v-else-if="github.loadingPrs && github.prs.length === 0" class="pane-empty">
            {{ t('github.reviewLoadingPrs') }}
          </div>
          <div v-else-if="localError" class="pane-error">{{ localError }}</div>
          <div v-else-if="github.prs.length === 0" class="pane-empty">
            {{ t('github.reviewNoPrs') }}
          </div>
          <button
            v-for="item in github.prs"
            :key="prKeyOf(item.repoFullName, item.number)"
            type="button"
            class="pr-card"
            :class="{ active: selectedPrKey === prKeyOf(item.repoFullName, item.number) }"
            @click="selectPrItem(item)"
          >
            <div class="pr-card-top">
              <span class="pr-num">#{{ item.number }}</span>
              <span v-if="item.draft" class="pr-draft-pill">{{ t('github.prDraftBadge') }}</span>
              <span class="pr-time">{{ formatDate(item.updatedAt) }}</span>
            </div>
            <div class="pr-card-title" :title="item.title">{{ item.title }}</div>
            <div class="pr-card-meta">
              <span>{{ item.authorLogin }}</span>
              <span v-if="item.changedFiles > 0" class="pr-diff-nums">
                <span class="stat-add">+{{ item.additions }}</span>
                <span class="stat-del">-{{ item.deletions }}</span>
              </span>
            </div>
          </button>
          <div
            v-if="github.hasMorePrs || github.loadingMorePrs"
            ref="prListSentinelRef"
            class="infinite-sentinel"
          >
            {{
              github.loadingMorePrs
                ? t('github.reviewLoadingPrs')
                : t('git.scrollToLoadMore')
            }}
          </div>
        </div>
      </aside>

      <!-- 中栏：PR 详情头 + 改动文件条 + Diff 渲染器 -->
      <section class="review-center">
        <div v-if="github.loadingPrDetail" class="pane-empty">
          {{ t('github.reviewLoadingDetail') }}
        </div>
        <div v-else-if="!currentDetail" class="pane-empty">
          {{ t('github.reviewSelectPrHint') }}
        </div>
        <template v-else>
          <div class="pr-detail-header">
            <div class="pr-detail-title-row">
              <span class="pr-detail-num">#{{ currentDetail.summary.number }}</span>
              <h4 class="pr-detail-title">{{ currentDetail.summary.title }}</h4>
              <button
                type="button"
                class="mini-btn"
                @click="handleOpenCurrentPrExternal"
              >
                {{ t('github.openInGitHub') }}
              </button>
            </div>
            <div class="pr-detail-meta">
              <span
                v-if="isCrossRepoPr"
                class="cross-repo-badge"
                :title="
                  t('github.reviewCrossRepoFixDisabledHint', {
                    repo: currentDetail.summary.repoFullName,
                  })
                "
              >
                {{ t('github.reviewCrossRepoBadge', { repo: currentDetail.summary.repoFullName }) }}
              </span>
              <span class="branch-badge">
                {{ currentDetail.summary.headBranch }} -> {{ currentDetail.summary.baseBranch }}
              </span>
              <span>{{ currentDetail.summary.authorLogin }}</span>
              <span class="stat-add">+{{ currentDetail.summary.additions }}</span>
              <span class="stat-del">-{{ currentDetail.summary.deletions }}</span>
              <span>
                {{
                  currentDetail.summary.changedFiles > currentDetail.files.length
                    ? t('github.reviewFilesTruncatedCount', {
                        shown: currentDetail.files.length,
                        total: currentDetail.summary.changedFiles,
                      })
                    : t('github.reviewFilesCount', { count: currentDetail.files.length })
                }}
              </span>
              <button
                v-if="currentDetail.body"
                type="button"
                class="text-toggle-btn"
                @click="showPrBody = !showPrBody"
              >
                {{ showPrBody ? t('github.reviewHideDesc') : t('github.reviewShowDesc') }}
              </button>
            </div>
            <pre v-if="showPrBody && currentDetail.body" class="pr-body-preview">{{
              currentDetail.body
            }}</pre>
          </div>

          <!-- 改动文件横向选择条 -->
          <div class="pr-files-strip">
            <button
              v-for="file in currentDetail.files"
              :key="file.filename"
              type="button"
              class="pr-file-chip"
              :class="{ active: selectedFile?.filename === file.filename }"
              :title="file.filename"
              @click="selectedFile = file"
            >
              <span class="file-chip-name">{{ file.filename }}</span>
              <span class="file-chip-stat">+{{ file.additions }}/-{{ file.deletions }}</span>
              <span v-if="findingsCountByFile[file.filename]" class="finding-dot-badge">
                {{ findingsCountByFile[file.filename] }}
              </span>
            </button>
          </div>

          <div class="pr-diff-stage">
            <GitDiffViewer
              :diff="activeFileDiff"
              :loading="false"
              :empty-hint="t('git.selectFileToDiff')"
            />
          </div>
        </template>
      </section>

      <!-- 右栏：双分页（AI 审查 / 评审讨论）+ 底部可折叠评审提交抽屉 -->
      <aside class="review-ai-pane">
        <div class="ai-pane-header">
          <div class="right-pane-tabs" role="tablist">
            <button
              type="button"
              class="right-tab-btn"
              :class="{ active: rightPaneTab === 'ai' }"
              role="tab"
              :aria-selected="rightPaneTab === 'ai'"
              @click="rightPaneTab = 'ai'"
            >
              <span>{{ t('github.reviewRightTabAi') }}</span>
              <span
                v-if="(github.aiReviewResult?.findings.length ?? 0) > 0"
                class="right-tab-badge"
              >
                {{ github.aiReviewResult?.findings.length }}
              </span>
            </button>
            <button
              type="button"
              class="right-tab-btn"
              :class="{ active: rightPaneTab === 'discussion' }"
              role="tab"
              :aria-selected="rightPaneTab === 'discussion'"
              @click="rightPaneTab = 'discussion'"
            >
              <span>{{ t('github.reviewRightTabDiscussion') }}</span>
              <span v-if="allDiscussionItems.length > 0" class="right-tab-badge">
                {{ allDiscussionItems.length }}
              </span>
            </button>
          </div>
          <span
            v-if="rightPaneTab === 'ai' && github.aiReviewResult?.model"
            class="ai-model-tag"
            :title="github.aiReviewResult.model"
          >
            {{ github.aiReviewResult.model }}
          </span>
        </div>

        <!-- 分页 1：AI 代码审查工作区 -->
        <template v-if="rightPaneTab === 'ai'">
          <div class="ai-run-box">
            <input
              v-model="focusPrompt"
              type="text"
              class="pr-url-input"
              :disabled="!currentDetail || github.reviewingPr"
              :placeholder="t('github.reviewFocusPlaceholder')"
            />
            <button
              type="button"
              class="ai-run-btn"
              :disabled="!currentDetail || github.reviewingPr"
              @click="handleRunAiReview"
            >
              {{
                github.reviewingPr
                  ? t('github.reviewAiRunning')
                  : t('github.reviewAiStartBtn')
              }}
            </button>
          </div>

          <div class="ai-findings-scroll">
            <div v-if="!currentDetail" class="pane-empty">
              {{ t('github.reviewSelectPrHint') }}
            </div>
            <div v-else-if="!github.aiReviewResult && !github.reviewingPr" class="pane-empty">
              {{ t('github.reviewAiIdleHint') }}
            </div>
            <template v-else-if="github.aiReviewResult">
              <div class="ai-summary-card">
                <div class="ai-summary-label">{{ t('github.reviewAiSummaryLabel') }}</div>
                <p class="ai-summary-text">{{ github.aiReviewResult.summary }}</p>
              </div>

              <div
                v-if="github.aiReviewResult.findings.length === 0"
                class="ai-clean-hint"
              >
                {{ t('github.reviewAiNoFindings') }}
              </div>

              <div
                v-for="(finding, idx) in github.aiReviewResult.findings"
                :key="idx"
                class="finding-card"
                :class="`sev-${finding.severity}`"
              >
                <div class="finding-top">
                  <span class="sev-badge" :class="`sev-${finding.severity}`">
                    {{ severityLabel(finding.severity) }}
                  </span>
                  <button
                    v-if="finding.file"
                    type="button"
                    class="finding-loc-btn"
                    @click="jumpToFindingFile(finding)"
                  >
                    {{ finding.line ? `${finding.file}:${finding.line}` : finding.file }}
                  </button>
                </div>
                <div class="finding-title">{{ finding.title }}</div>
                <p class="finding-exp">{{ finding.explanation }}</p>
                <p v-if="finding.suggestedFix" class="finding-fix">
                  <strong>{{ t('github.reviewSuggestedFix') }}：</strong>{{ finding.suggestedFix }}
                </p>
                <div class="finding-actions">
                  <label class="finding-check">
                    <input
                      type="checkbox"
                      :checked="selectedFindingIndices.has(idx)"
                      @change="toggleFindingSelection(idx)"
                    />
                    <span>{{ t('github.reviewIncludeInComment') }}</span>
                  </label>
                  <button
                    type="button"
                    class="fix-in-chat-btn"
                    :disabled="isCrossRepoPr"
                    :title="
                      isCrossRepoPr
                        ? t('github.reviewCrossRepoFixDisabledHint', {
                            repo: currentDetail?.summary.repoFullName ?? '',
                          })
                        : t('github.reviewFixInChat')
                    "
                    @click="sendFindingToJarvis(finding)"
                  >
                    {{ t('github.reviewFixInChat') }}
                  </button>
                </div>
              </div>
            </template>
          </div>
        </template>

        <!-- 分页 2：独立全高「评审讨论」时间线（支持 Markdown 渲染与行内批注一键跳转文件 Diff） -->
        <div v-else ref="discussionScrollRef" class="discussion-scroll">
          <div v-if="!currentDetail" class="pane-empty">
            {{ t('github.reviewSelectPrHint') }}
          </div>
          <div v-else-if="allDiscussionItems.length === 0" class="pane-empty">
            {{ t('github.reviewDiscussionEmpty') }}
          </div>
          <template v-else>
            <article
              v-for="c in allDiscussionItems"
              :key="`${c.path ?? 'comment'}-${c.id}-${c.createdAt}`"
              class="comment-card"
            >
              <header class="comment-card-header">
                <strong class="comment-author">{{ c.authorLogin }}</strong>
                <span v-if="c.createdAt" class="comment-time">{{ formatDate(c.createdAt) }}</span>
              </header>
              <button
                v-if="c.path"
                type="button"
                class="comment-path-btn"
                @click="jumpToFilePath(c.path)"
              >
                {{ c.line ? `${c.path}:${c.line}` : c.path }}
              </button>
              <div class="comment-md-body">
                <StreamingMarkdown :content="c.body" />
              </div>
            </article>
          </template>
        </div>

        <!-- 底部：可折叠评审提交抽屉（默认紧凑一行，释放阅读高度） -->
        <div v-if="currentDetail" class="submit-review-drawer" :class="{ expanded: composerExpanded }">
          <button
            type="button"
            class="composer-toggle-bar"
            @click="composerExpanded = !composerExpanded"
          >
            <span class="composer-toggle-left">
              <svg
                class="composer-chevron"
                :class="{ rotated: composerExpanded }"
                viewBox="0 0 24 24"
                width="13"
                height="13"
                stroke="currentColor"
                stroke-width="2.2"
                fill="none"
                stroke-linecap="round"
                stroke-linejoin="round"
                aria-hidden="true"
              >
                <polyline points="18 15 12 9 6 15"></polyline>
              </svg>
              <span>
                {{
                  composerExpanded
                    ? t('github.reviewComposerCollapse')
                    : t('github.reviewComposerExpand')
                }}
              </span>
            </span>
            <span
              class="selected-count-pill"
              :class="{ active: selectedFindingIndices.size > 0 }"
            >
              {{ t('github.reviewSelectedInlineCount', { count: selectedFindingIndices.size }) }}
            </span>
          </button>

          <div v-if="composerExpanded" class="submit-review-box">
            <div class="submit-review-row">
              <select v-model="reviewEvent" class="event-select">
                <option value="COMMENT">{{ t('github.reviewEventComment') }}</option>
                <option value="APPROVE" :disabled="isOwnPr">{{ t('github.reviewEventApprove') }}</option>
                <option value="REQUEST_CHANGES" :disabled="isOwnPr">
                  {{ t('github.reviewEventRequestChanges') }}
                </option>
              </select>
            </div>
            <p v-if="isOwnPr" class="own-pr-hint">{{ t('github.reviewOwnPrCommentOnlyHint') }}</p>
            <textarea
              v-model="reviewBody"
              class="review-textarea"
              rows="3"
              :placeholder="t('github.reviewBodyPlaceholder')"
            ></textarea>
            <button
              type="button"
              class="submit-review-btn"
              :disabled="github.busyAction === 'submitPrReview' || !github.hasRepoScope"
              @click="handleSubmitReview"
            >
              {{
                github.busyAction === 'submitPrReview'
                  ? t('github.reviewSubmittingBtn')
                  : t('github.reviewSubmitBtn')
              }}
            </button>
          </div>
        </div>
      </aside>
    </template>
  </div>
</template>

<style scoped>
.git-review-tab {
  display: flex;
  gap: 10px;
  flex: 1;
  min-height: 0;
  overflow: hidden;
}

.review-login-gate {
  flex: 1;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 24px;
}

.login-gate-card {
  max-width: 440px;
  width: 100%;
  background: var(--bg-panel);
  border: 1px solid var(--glass-border-subtle);
  border-radius: var(--radius-md);
  padding: 20px;
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.login-gate-card h3 {
  margin: 0;
  font-size: 0.94rem;
}

.gate-desc {
  margin: 0;
  font-size: 0.8rem;
  line-height: 1.55;
  color: var(--text-muted);
}

.gate-error {
  margin: 0;
  font-size: 0.78rem;
  color: #b91c1c;
}

.inline-device-box {
  padding: 10px;
  border-radius: 8px;
  background: color-mix(in srgb, var(--accent-blue) 6%, var(--surface-1));
  border: 1px solid color-mix(in srgb, var(--accent-blue) 28%, transparent);
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.code-line {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
}

.user-code {
  font-family: var(--font-mono);
  font-size: 1.05rem;
  font-weight: 700;
  letter-spacing: 0.1em;
  padding: 3px 9px;
  border-radius: 6px;
  background: var(--bg-panel);
  border: 1px solid var(--glass-border);
  user-select: all;
}

.code-footer {
  display: flex;
  align-items: center;
  justify-content: space-between;
  font-size: 0.73rem;
  color: var(--text-muted);
}

/* 左栏：PR 列表 */
.review-sidebar {
  width: 260px;
  flex-shrink: 0;
  background: var(--bg-panel);
  border: 1px solid var(--glass-border-subtle);
  border-radius: var(--radius-md);
  display: flex;
  flex-direction: column;
  min-height: 0;
  overflow: hidden;
}

.pr-url-box {
  display: flex;
  gap: 6px;
  padding: 8px;
  border-bottom: 1px solid var(--glass-border-subtle);
}

.pr-url-input {
  flex: 1;
  min-width: 0;
  height: 28px;
  border: 1px solid var(--glass-border);
  border-radius: var(--radius-sm);
  background: var(--surface-1);
  color: var(--text-main);
  padding: 0 8px;
  font-size: 0.75rem;
}

.pr-url-input:focus {
  outline: none;
  border-color: var(--accent-blue);
}

.scope-bar {
  display: flex;
  align-items: center;
  gap: 4px;
  padding: 6px 8px;
  border-bottom: 1px solid var(--glass-border-subtle);
}

.scope-pill {
  flex: 1;
  min-width: 0;
  height: 24px;
  padding: 0 4px;
  border: 1px solid var(--glass-border-subtle);
  border-radius: 5px;
  background: var(--surface-1);
  color: var(--text-muted);
  font-size: 0.7rem;
  cursor: pointer;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.scope-pill.active {
  background: color-mix(in srgb, var(--accent-blue) 12%, transparent);
  border-color: color-mix(in srgb, var(--accent-blue) 45%, transparent);
  color: var(--accent-blue);
  font-weight: 600;
}

.scope-pill:disabled {
  opacity: 0.4;
  cursor: not-allowed;
}

.scope-refresh-btn {
  width: 24px;
  height: 24px;
  padding: 0;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  border: 1px solid var(--glass-border-subtle);
  border-radius: 5px;
  background: var(--bg-panel);
  color: var(--text-muted);
  cursor: pointer;
  flex-shrink: 0;
}

.scope-refresh-btn:disabled {
  opacity: 0.4;
  cursor: not-allowed;
}

.pr-list-scroll {
  flex: 1;
  overflow-y: auto;
  padding: 6px;
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.pr-card {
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

.pr-card:hover {
  background: var(--bg-hover);
}

.pr-card.active {
  background: color-mix(in srgb, var(--accent-blue) 10%, transparent);
  border-color: color-mix(in srgb, var(--accent-blue) 40%, transparent);
}

.pr-card-top {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 0.7rem;
}

.pr-num {
  font-family: var(--font-mono);
  font-weight: 700;
  color: var(--accent-blue);
}

.pr-draft-pill {
  padding: 0 5px;
  border-radius: 999px;
  background: var(--surface-1);
  border: 1px solid var(--glass-border);
  color: var(--text-muted);
  font-size: 0.64rem;
}

.pr-time {
  margin-left: auto;
  color: var(--text-muted);
  font-family: var(--font-mono);
  font-size: 0.66rem;
}

.pr-card-title {
  font-size: 0.78rem;
  font-weight: 500;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.pr-card-meta {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 0.69rem;
  color: var(--text-muted);
  overflow: hidden;
}

.pr-diff-nums {
  margin-left: auto;
  display: inline-flex;
  gap: 4px;
  font-family: var(--font-mono);
}

/* 中栏：PR 详情与 Diff */
.review-center {
  flex: 1;
  min-width: 320px;
  display: flex;
  flex-direction: column;
  gap: 8px;
  min-height: 0;
  overflow: hidden;
}

.pr-detail-header {
  background: var(--bg-panel);
  border: 1px solid var(--glass-border-subtle);
  border-radius: var(--radius-md);
  padding: 10px 12px;
  display: flex;
  flex-direction: column;
  gap: 6px;
  flex-shrink: 0;
}

.pr-detail-title-row {
  display: flex;
  align-items: center;
  gap: 8px;
}

.pr-detail-num {
  font-family: var(--font-mono);
  font-weight: 700;
  color: var(--accent-blue);
  font-size: 0.85rem;
}

.pr-detail-title {
  margin: 0;
  flex: 1;
  font-size: 0.88rem;
  font-weight: 600;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.pr-detail-meta {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
  font-size: 0.74rem;
  color: var(--text-muted);
}

.cross-repo-badge {
  font-family: var(--font-mono);
  font-size: 0.7rem;
  font-weight: 600;
  padding: 1px 6px;
  border-radius: 4px;
  background: rgba(217, 119, 6, 0.14);
  border: 1px solid rgba(217, 119, 6, 0.32);
  color: #b45309;
}

.branch-badge {
  font-family: var(--font-mono);
  font-size: 0.72rem;
  padding: 1px 6px;
  border-radius: 4px;
  background: var(--surface-1);
  border: 1px solid var(--glass-border-subtle);
  color: var(--text-main);
}

.text-toggle-btn {
  border: none;
  background: transparent;
  color: var(--accent-blue);
  font-size: 0.73rem;
  cursor: pointer;
  padding: 0;
}

.pr-body-preview {
  margin: 4px 0 0;
  padding: 8px 10px;
  max-height: 140px;
  overflow-y: auto;
  border-radius: var(--radius-sm);
  background: var(--surface-1);
  border: 1px solid var(--glass-border-subtle);
  white-space: pre-wrap;
  word-break: break-word;
  font-family: inherit;
  font-size: 0.76rem;
  line-height: 1.5;
}

.pr-files-strip {
  display: flex;
  align-items: center;
  gap: 6px;
  overflow-x: auto;
  padding-bottom: 2px;
  flex-shrink: 0;
}

.pr-file-chip {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  height: 28px;
  padding: 0 9px;
  border-radius: var(--radius-sm);
  border: 1px solid var(--glass-border-subtle);
  background: var(--bg-panel);
  color: var(--text-main);
  font-family: var(--font-mono);
  font-size: 0.72rem;
  cursor: pointer;
  flex-shrink: 0;
  max-width: 240px;
}

.pr-file-chip.active {
  border-color: var(--accent-blue);
  background: color-mix(in srgb, var(--accent-blue) 10%, transparent);
  color: var(--accent-blue);
}

.file-chip-name {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.file-chip-stat {
  font-size: 0.67rem;
  color: var(--text-muted);
  flex-shrink: 0;
}

.finding-dot-badge {
  font-size: 0.65rem;
  font-weight: 700;
  padding: 0 5px;
  border-radius: 999px;
  background: rgba(220, 38, 38, 0.14);
  color: #b91c1c;
}

.pr-diff-stage {
  flex: 1;
  min-height: 0;
}

/* 右栏：AI 代码审查与评审讨论 */
.review-ai-pane {
  width: 372px;
  flex-shrink: 0;
  background: var(--bg-panel);
  border: 1px solid var(--glass-border-subtle);
  border-radius: var(--radius-md);
  display: flex;
  flex-direction: column;
  min-height: 0;
  overflow: hidden;
}

.ai-pane-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 7px 9px;
  border-bottom: 1px solid var(--glass-border-subtle);
  flex-shrink: 0;
}

.right-pane-tabs {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  padding: 2px;
  border-radius: 7px;
  background: var(--surface-1);
  border: 1px solid var(--glass-border-subtle);
}

.right-tab-btn {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  height: 24px;
  padding: 0 9px;
  border: none;
  border-radius: 5px;
  background: transparent;
  color: var(--text-muted);
  font-size: 0.74rem;
  font-weight: 500;
  cursor: pointer;
  white-space: nowrap;
}

.right-tab-btn.active {
  background: var(--bg-panel);
  color: var(--text-main);
  font-weight: 600;
  box-shadow: 0 1px 2px rgba(0, 0, 0, 0.06);
}

.right-tab-badge {
  font-size: 0.66rem;
  font-family: var(--font-mono);
  padding: 0 5px;
  border-radius: 999px;
  background: color-mix(in srgb, var(--accent-blue) 14%, transparent);
  color: var(--accent-blue);
}

.ai-model-tag {
  font-family: var(--font-mono);
  font-size: 0.67rem;
  padding: 1px 6px;
  border-radius: 999px;
  background: var(--surface-1);
  color: var(--text-muted);
  max-width: 118px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.ai-run-box {
  display: flex;
  gap: 6px;
  padding: 8px 10px;
  border-bottom: 1px solid var(--glass-border-subtle);
  flex-shrink: 0;
}

.ai-run-btn {
  height: 28px;
  padding: 0 10px;
  border-radius: var(--radius-sm);
  border: none;
  background: var(--accent-blue);
  color: #fff;
  font-size: 0.74rem;
  font-weight: 600;
  cursor: pointer;
  white-space: nowrap;
}

.ai-run-btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

.ai-findings-scroll,
.discussion-scroll {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  padding: 8px 10px;
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.ai-summary-card {
  flex-shrink: 0;
  padding: 9px 10px;
  border-radius: var(--radius-sm);
  background: var(--surface-1);
  border: 1px solid var(--glass-border-subtle);
}

.ai-summary-label {
  font-size: 0.72rem;
  font-weight: 600;
  color: var(--text-muted);
  margin-bottom: 4px;
}

.ai-summary-text {
  margin: 0;
  font-size: 0.77rem;
  line-height: 1.5;
  color: var(--text-main);
}

.ai-clean-hint {
  flex-shrink: 0;
  padding: 10px;
  border-radius: var(--radius-sm);
  background: rgba(22, 163, 74, 0.08);
  color: #15803d;
  font-size: 0.77rem;
}

.finding-card {
  flex-shrink: 0;
  padding: 9px 10px;
  border-radius: var(--radius-sm);
  border: 1px solid var(--glass-border-subtle);
  background: var(--surface-1);
  display: flex;
  flex-direction: column;
  gap: 5px;
}

.finding-card.sev-critical {
  border-left: 3px solid #dc2626;
}

.finding-card.sev-warning {
  border-left: 3px solid #d97706;
}

.finding-card.sev-suggestion {
  border-left: 3px solid var(--accent-blue);
}

.finding-top {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}

.sev-badge {
  font-size: 0.66rem;
  font-weight: 600;
  padding: 1px 6px;
  border-radius: 999px;
}

.sev-badge.sev-critical {
  background: rgba(220, 38, 38, 0.14);
  color: #b91c1c;
}

.sev-badge.sev-warning {
  background: rgba(217, 119, 6, 0.14);
  color: #b45309;
}

.sev-badge.sev-suggestion {
  background: color-mix(in srgb, var(--accent-blue) 12%, transparent);
  color: var(--accent-blue);
}

.finding-loc-btn {
  border: none;
  background: transparent;
  color: var(--accent-blue);
  font-family: var(--font-mono);
  font-size: 0.7rem;
  cursor: pointer;
  padding: 0;
  text-align: left;
  word-break: break-all;
}

.finding-loc-btn:hover {
  text-decoration: underline;
}

.finding-title {
  font-size: 0.8rem;
  font-weight: 600;
}

.finding-exp,
.finding-fix {
  margin: 0;
  font-size: 0.75rem;
  line-height: 1.5;
  color: var(--text-soft);
}

.finding-actions {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  margin-top: 2px;
}

.finding-check {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-size: 0.72rem;
  color: var(--text-muted);
  cursor: pointer;
}

.fix-in-chat-btn {
  border: 1px solid color-mix(in srgb, var(--accent-blue) 40%, transparent);
  background: var(--bg-panel);
  color: var(--accent-blue);
  border-radius: 5px;
  padding: 2px 7px;
  font-size: 0.7rem;
  cursor: pointer;
}

.fix-in-chat-btn:hover:not(:disabled) {
  background: color-mix(in srgb, var(--accent-blue) 10%, transparent);
}

.fix-in-chat-btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

/* 评审讨论时间线卡片（Markdown 渲染 + 显式 flex-shrink: 0 杜绝压缩裁切） */
.comment-card {
  flex-shrink: 0;
  padding: 9px 10px;
  border-radius: var(--radius-sm);
  border: 1px solid var(--glass-border-subtle);
  background: var(--surface-1);
  display: flex;
  flex-direction: column;
  gap: 5px;
}

.comment-card-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}

.comment-author {
  font-size: 0.76rem;
  color: var(--text-main);
}

.comment-time {
  font-size: 0.68rem;
  color: var(--text-muted);
}

.comment-path-btn {
  align-self: flex-start;
  border: 1px solid color-mix(in srgb, var(--accent-blue) 32%, transparent);
  background: color-mix(in srgb, var(--accent-blue) 8%, var(--bg-panel));
  color: var(--accent-blue);
  border-radius: 4px;
  padding: 1px 6px;
  font-family: var(--font-mono);
  font-size: 0.68rem;
  cursor: pointer;
  max-width: 100%;
  word-break: break-all;
  text-align: left;
}

.comment-path-btn:hover {
  background: color-mix(in srgb, var(--accent-blue) 15%, var(--bg-panel));
}

.comment-md-body {
  font-size: 0.75rem;
  line-height: 1.5;
  color: var(--text-soft);
  word-break: break-word;
}

.comment-md-body :deep(.md-paragraph) {
  margin: 0 0 6px;
}

.comment-md-body :deep(.md-paragraph:last-child) {
  margin-bottom: 0;
}

.comment-md-body :deep(.md-h1),
.comment-md-body :deep(.md-h2),
.comment-md-body :deep(.md-h3),
.comment-md-body :deep(.md-h4) {
  margin: 6px 0 4px;
  font-size: 0.78rem;
  font-weight: 600;
  color: var(--text-main);
}

.comment-md-body :deep(ul),
.comment-md-body :deep(ol) {
  margin: 4px 0 6px;
  padding-left: 16px;
}

.comment-md-body :deep(li) {
  margin-bottom: 3px;
}

.comment-md-body :deep(code) {
  font-size: 0.71rem;
}

/* 底部可折叠评审提交抽屉 */
.submit-review-drawer {
  flex-shrink: 0;
  border-top: 1px solid var(--glass-border-subtle);
  background: var(--surface-1);
  display: flex;
  flex-direction: column;
}

.composer-toggle-bar {
  width: 100%;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 8px 10px;
  border: none;
  background: transparent;
  color: var(--text-main);
  font-size: 0.76rem;
  font-weight: 600;
  cursor: pointer;
}

.composer-toggle-bar:hover {
  background: color-mix(in srgb, var(--text-main) 4%, transparent);
}

.composer-toggle-left {
  display: inline-flex;
  align-items: center;
  gap: 5px;
}

.composer-chevron {
  transition: transform 0.16s ease;
  color: var(--text-muted);
}

.composer-chevron.rotated {
  transform: rotate(180deg);
}

.selected-count-pill {
  font-size: 0.69rem;
  font-weight: 500;
  padding: 2px 7px;
  border-radius: 999px;
  background: var(--bg-panel);
  border: 1px solid var(--glass-border-subtle);
  color: var(--text-muted);
  white-space: nowrap;
}

.selected-count-pill.active {
  background: color-mix(in srgb, var(--accent-blue) 12%, var(--bg-panel));
  border-color: color-mix(in srgb, var(--accent-blue) 45%, transparent);
  color: var(--accent-blue);
  font-weight: 600;
}

.submit-review-box {
  padding: 0 10px 10px;
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.submit-review-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}

.event-select {
  height: 26px;
  border: 1px solid var(--glass-border);
  border-radius: 5px;
  background: var(--bg-panel);
  color: var(--text-main);
  font-size: 0.73rem;
  padding: 0 6px;
}

.selected-count-hint {
  font-size: 0.71rem;
  color: var(--text-muted);
}

.own-pr-hint {
  margin: 0;
  font-size: 0.71rem;
  line-height: 1.45;
  color: var(--text-muted);
}

.review-textarea {
  width: 100%;
  resize: none;
  border: 1px solid var(--glass-border);
  border-radius: var(--radius-sm);
  background: var(--bg-panel);
  color: var(--text-main);
  padding: 6px 8px;
  font-size: 0.76rem;
  line-height: 1.45;
  font-family: inherit;
}

.review-textarea:focus {
  outline: none;
  border-color: var(--accent-blue);
}

.submit-review-btn {
  height: 30px;
  border: none;
  border-radius: var(--radius-sm);
  background: var(--btn-primary-bg);
  color: var(--btn-primary-fg);
  font-size: 0.78rem;
  font-weight: 600;
  cursor: pointer;
}

.submit-review-btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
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

.mini-btn.primary {
  background: var(--btn-primary-bg);
  color: var(--btn-primary-fg);
  border-color: transparent;
}

.mini-btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

.stat-add { color: #16a34a; font-family: var(--font-mono); }
.stat-del { color: #dc2626; font-family: var(--font-mono); }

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
