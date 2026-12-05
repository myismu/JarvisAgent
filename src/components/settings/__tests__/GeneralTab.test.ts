// @vitest-environment happy-dom
/**
 * GeneralTab.vue 组件测试
 *
 * 验证常规设置页的折叠收纳架构与精简文案表现：
 * 1. 顶部语言项常驻单行且无冗余描述；默认仅展开「Agent 交互」，其余 5 个分组折叠并显示当前摘要
 * 2. 点击任意分组标题可独立展开/收起，且修改配置后折叠摘要能实时联动更新
 * 3. 自解释配置项不渲染多余说明文字，保留交互按钮与精简提示
 */
import { afterEach, describe, expect, it, vi } from 'vitest'
import { flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { nextTick } from 'vue'
import GeneralTab from '../GeneralTab.vue'
import { createTestPlugins } from '../../../test-utils/componentTestHelper'

const invokeMock = vi.fn(async (cmd: string) => {
  if (cmd === 'get_shell_settings') {
    return {
      mode: 'auto',
      gitBashPath: null,
      detectedBashPath: 'C:/Program Files/Git/bin/bash.exe',
      platformSupported: true,
      error: null,
    }
  }
  if (cmd === 'get_ui_preferences') {
    return {}
  }
  if (cmd === 'save_ui_preferences') {
    return null
  }
  return null
})

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (...args: unknown[]) => invokeMock(...(args as [string])),
}))

vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn().mockResolvedValue(() => {}),
  emit: vi.fn().mockResolvedValue(undefined),
}))

describe('GeneralTab.vue', () => {
  const wrappers: VueWrapper[] = []

  afterEach(() => {
    while (wrappers.length > 0) {
      wrappers.pop()?.unmount()
    }
    invokeMock.mockClear()
  })

  const mountGeneralTab = async () => {
    const { plugins } = createTestPlugins()
    const wrapper = mount(GeneralTab, {
      props: {
        visible: true,
        actionLoading: false,
      },
      global: {
        plugins,
      },
    })
    wrappers.push(wrapper)
    await flushPromises()
    await nextTick()
    return wrapper
  }

  it('默认仅展开 Agent 交互，其余 5 个低频分组默认折叠并展示当前摘要', async () => {
    const wrapper = await mountGeneralTab()

    // 顶部语言卡片无多余描述文本
    const languageCard = wrapper.find('.setting-card-compact')
    expect(languageCard.exists()).toBe(true)
    expect(languageCard.find('.setting-desc').exists()).toBe(false)

    // 6 个可折叠分组：仅 agent 默认展开
    const agentSection = wrapper.find('[data-section="agent"]')
    expect(agentSection.find('.section-header-btn').attributes('aria-expanded')).toBe('true')
    expect(agentSection.find('.section-body').exists()).toBe(true)
    expect(agentSection.find('.section-summary').exists()).toBe(false)

    const collapsedIds = ['loopLimits', 'conversation', 'notification', 'runtime', 'git', 'window'] as const
    for (const id of collapsedIds) {
      const section = wrapper.find(`[data-section="${id}"]`)
      expect(section.find('.section-header-btn').attributes('aria-expanded')).toBe('false')
      expect(section.find('.section-body').exists()).toBe(false)
      expect(section.find('.section-summary').text().trim().length).toBeGreaterThan(0)
    }

    // 验证执行上限默认折叠摘要
    const loopLimitsSummary = wrapper.find('[data-section="loopLimits"] .section-summary').text()
    expect(loopLimitsSummary).toContain('50/200')
    expect(loopLimitsSummary).toContain('50')

    // 验证合并后的运行环境与数据摘要同时涵盖 Shell、网络重试策略与崩溃保护状态
    const runtimeSummary = wrapper.find('[data-section="runtime"] .section-summary').text()
    expect(runtimeSummary).toContain('Shell')
    expect(runtimeSummary).toContain('网络重试持久')
    expect(runtimeSummary).toContain('崩溃保护')
  })

  it('展开运行环境与数据分组可切换 API 网络重试策略并实时更新折叠摘要', async () => {
    const wrapper = await mountGeneralTab()
    const runtimeSection = wrapper.find('[data-section="runtime"]')
    await runtimeSection.find('.section-header-btn').trigger('click')

    const extendedBtn = runtimeSection
      .findAll('.display-mode-btn')
      .find((btn) => btn.text().trim() === '超长')
    expect(extendedBtn).toBeDefined()
    await extendedBtn!.trigger('click')

    expect(runtimeSection.text()).toContain('最多重试 14 次')

    // 收起后摘要应同步反映为超长档
    await runtimeSection.find('.section-header-btn').trigger('click')
    expect(runtimeSection.find('.section-summary').text()).toContain('网络重试超长')
  })

  it('点击标题可独立展开/收起分组，修改设置后折叠摘要实时更新', async () => {
    const wrapper = await mountGeneralTab()

    // 收起默认展开的 Agent 交互分组，应展示摘要
    const agentSection = wrapper.find('[data-section="agent"]')
    await agentSection.find('.section-header-btn').trigger('click')
    expect(agentSection.find('.section-body').exists()).toBe(false)
    expect(agentSection.find('.section-summary').text()).toContain('·')

    // 展开窗口与布局分组，切换监控窗口位置到左侧后再收起，验证摘要联动
    const windowSection = wrapper.find('[data-section="window"]')
    await windowSection.find('.section-header-btn').trigger('click')
    expect(windowSection.find('.section-body').exists()).toBe(true)

    const leftBtn = windowSection
      .findAll('.display-mode-btn')
      .find((btn) => btn.text().trim() === '左侧')
    expect(leftBtn).toBeDefined()
    await leftBtn!.trigger('click')

    // 监控窗口位置行已去掉冗余描述；仅恢复布局行保留简短说明
    expect(windowSection.findAll('.setting-desc')).toHaveLength(1)

    await windowSection.find('.section-header-btn').trigger('click')
    expect(windowSection.find('.section-body').exists()).toBe(false)
    expect(windowSection.find('.section-summary').text()).toBe('监控窗口左侧')
  })

  it('展开通知与对话分组时，自解释配置项不渲染多余说明文本', async () => {
    const wrapper = await mountGeneralTab()

    // 对话与消息：折叠态摘要应包含余额总开关状态；展开后自动跟随滚动无描述，仅平台余额总开关与图片压缩档位保留简短说明
    const conversationSection = wrapper.find('[data-section="conversation"]')
    expect(conversationSection.find('.section-summary').text()).toContain('余额开')
    await conversationSection.find('.section-header-btn').trigger('click')
    expect(conversationSection.findAll('.setting-desc')).toHaveLength(2)

    // 通知与提示音：音色与音量项无冗余描述，仅触发时机与任务栏闪烁保留简短说明
    const notificationSection = wrapper.find('[data-section="notification"]')
    await notificationSection.find('.section-header-btn').trigger('click')
    expect(notificationSection.findAll('.setting-desc')).toHaveLength(2)
  })
})
