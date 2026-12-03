/**
 * # github.ts — GitHub 账号认证、仓库发布与克隆强类型 IPC API
 *
 * 封装与 Rust `command/github.rs` 对应的全部 GitHub Tauri 命令，供 `useGitHubStore` 与相关 UI 组件调用。
 *
 * ## Key Exports
 * - `githubGetAuthState()` / `githubSetClientId()`
 * - `githubStartDeviceLogin()` / `githubCancelDeviceLogin()`
 * - `githubRefreshProfile()` / `githubLogout()`
 * - `githubPublishRepo()` / `githubListRepos()` / `githubOpenUrl()`
 * - `githubStartClone()` / `githubCancelClone()` / `githubListCloneTasks()` / `githubDismissCloneTask()` / `githubClearFinishedCloneTasks()`
 * - `githubParseRepoFromDir()` / `githubGeneratePrDraft()` / `githubCreatePr()`
 * - `githubListPrs()` / `githubGetPrDetail()` / `githubAiReviewPr()` / `githubSubmitPrReview()`
 * - `githubListIssues()` / `githubGetIssueDetail()` / `githubListRepoLabels()` / `githubGenerateIssueDraft()` / `githubCreateIssue()`
 * - `githubListWorkflowRuns()` / `githubListWorkflowJobs()` / `githubCancelWorkflowRun()` / `githubGetFailedJobLogs()`
 * - `githubGenerateReleaseNotes()` / `githubCreateRelease()`
 */
import type { GitHubInlineReviewComment } from "../types";
import { invokeTyped } from "./commands";

export const githubGetAuthState = () => invokeTyped("github_get_auth_state");

export const githubSetClientId = (clientId: string | null) =>
  invokeTyped("github_set_client_id", { clientId });

export const githubStartDeviceLogin = () => invokeTyped("github_start_device_login");

export const githubCancelDeviceLogin = () => invokeTyped("github_cancel_device_login");

export const githubRefreshProfile = () => invokeTyped("github_refresh_profile");

export const githubLogout = () => invokeTyped("github_logout");

export const githubPublishRepo = (
  workingDir: string,
  name: string,
  description: string | null,
  isPrivate: boolean,
) => invokeTyped("github_publish_repo", { workingDir, name, description, isPrivate });

export const githubListRepos = (query?: string | null, page = 1, perPage = 50) =>
  invokeTyped("github_list_repos", { query: query ?? null, page, perPage });

export const githubStartClone = (
  cloneUrl: string,
  parentDir: string,
  folderName?: string | null,
  shallow = false,
) =>
  invokeTyped("github_start_clone", {
    cloneUrl,
    parentDir,
    folderName: folderName ?? null,
    shallow,
  });

export const githubCancelClone = (taskId: string) =>
  invokeTyped("github_cancel_clone", { taskId });

export const githubListCloneTasks = () => invokeTyped("github_list_clone_tasks");

export const githubDismissCloneTask = (taskId: string) =>
  invokeTyped("github_dismiss_clone_task", { taskId });

export const githubClearFinishedCloneTasks = () =>
  invokeTyped("github_clear_finished_clone_tasks");

export const githubOpenUrl = (url: string) => invokeTyped("github_open_url", { url });

export const githubParseRepoFromDir = (workingDir: string) =>
  invokeTyped("github_parse_repo_from_dir", { workingDir });

export const githubGeneratePrDraft = (workingDir: string, baseBranch: string) =>
  invokeTyped("github_generate_pr_draft", { workingDir, baseBranch });

export const githubCreatePr = (
  workingDir: string,
  title: string,
  body: string,
  headBranch: string,
  baseBranch: string,
  draft: boolean,
) =>
  invokeTyped("github_create_pr", {
    workingDir,
    title,
    body,
    headBranch,
    baseBranch,
    draft,
  });

/** 在指定 GitHub 仓库内按视角分页拉取 PR 列表（repo 全部 / created 我创建的 / review_requested 待我审查） */
export const githubListPrs = (
  scope: "created" | "review_requested" | "repo",
  repoFullName: string,
  page = 1,
  perPage = 30,
) =>
  invokeTyped("github_list_prs", {
    scope,
    repoFullName,
    page,
    perPage,
  });

export const githubGetPrDetail = (owner: string, repo: string, number: number) =>
  invokeTyped("github_get_pr_detail", { owner, repo, number });

export const githubAiReviewPr = (
  owner: string,
  repo: string,
  number: number,
  focusPrompt?: string | null,
) => invokeTyped("github_ai_review_pr", { owner, repo, number, focusPrompt: focusPrompt ?? null });

export const githubSubmitPrReview = (
  owner: string,
  repo: string,
  number: number,
  event: "COMMENT" | "APPROVE" | "REQUEST_CHANGES",
  body: string,
  inlineComments: GitHubInlineReviewComment[],
) =>
  invokeTyped("github_submit_pr_review", {
    owner,
    repo,
    number,
    event,
    body,
    inlineComments,
  });

export const githubListIssues = (
  owner: string,
  repo: string,
  state?: "open" | "closed" | "all" | null,
  assignee?: string | null,
  page = 1,
  perPage = 30,
) =>
  invokeTyped("github_list_issues", {
    owner,
    repo,
    state: state ?? "open",
    assignee: assignee ?? null,
    page,
    perPage,
  });

export const githubGetIssueDetail = (owner: string, repo: string, number: number) =>
  invokeTyped("github_get_issue_detail", { owner, repo, number });

export const githubListRepoLabels = (owner: string, repo: string) =>
  invokeTyped("github_list_repo_labels", { owner, repo });

export const githubGenerateIssueDraft = (
  workingDir: string | null,
  rawIdea: string,
  kind: "bug" | "feature" | "improvement",
  availableLabels?: string[] | null,
) =>
  invokeTyped("github_generate_issue_draft", {
    workingDir,
    rawIdea,
    kind,
    availableLabels: availableLabels ?? null,
  });

export const githubCreateIssue = (
  owner: string,
  repo: string,
  title: string,
  body: string,
  labels: string[],
  assignToSelf: boolean,
) => invokeTyped("github_create_issue", { owner, repo, title, body, labels, assignToSelf });

export const githubListWorkflowRuns = (
  owner: string,
  repo: string,
  branch?: string | null,
  perPage?: number | null,
) =>
  invokeTyped("github_list_workflow_runs", {
    owner,
    repo,
    branch: branch ?? null,
    perPage: perPage ?? null,
  });

/** 查询某次 GitHub Actions 运行最新尝试下的全部作业（Jobs）与步骤（Steps）明细 */
export const githubListWorkflowJobs = (owner: string, repo: string, runId: number) =>
  invokeTyped("github_list_workflow_jobs", { owner, repo, runId });

/** 请求停止（或强制停止）指定的 GitHub Actions 流水线运行 */
export const githubCancelWorkflowRun = (
  owner: string,
  repo: string,
  runId: number,
  force = false,
) => invokeTyped("github_cancel_workflow_run", { owner, repo, runId, force });

export const githubGetFailedJobLogs = (owner: string, repo: string, runId: number) =>
  invokeTyped("github_get_failed_job_logs", { owner, repo, runId });

/** 按指定作业 ID 拉取 GitHub Actions 原始文本日志（供 Git 界面原位终端展示） */
export const githubGetJobLogs = (owner: string, repo: string, jobId: number) =>
  invokeTyped("github_get_job_logs", { owner, repo, jobId });

export const githubGenerateReleaseNotes = (
  workingDir: string,
  targetTag: string,
  previousTag?: string | null,
) =>
  invokeTyped("github_generate_release_notes", {
    workingDir,
    targetTag,
    previousTag: previousTag ?? null,
  });

export const githubCreateRelease = (
  owner: string,
  repo: string,
  tagName: string,
  title: string,
  body: string,
  draft: boolean,
  prerelease: boolean,
) =>
  invokeTyped("github_create_release", {
    owner,
    repo,
    tagName,
    title,
    body,
    draft,
    prerelease,
  });
