/**
 * ESLint 扁平配置（Vue 3 + TypeScript）
 *
 * 聚焦高价值工程门禁：禁止显式 `any`、捕获未使用变量与 Vue 模板结构性错误，
 * 排除 Rust `ts-rs` 自动生成的 `src/types/generated/**`。
 */
import js from "@eslint/js";
import globals from "globals";
import tseslint from "typescript-eslint";
import pluginVue from "eslint-plugin-vue";
import vueParser from "vue-eslint-parser";

export default [
  {
    ignores: [
      "dist/**",
      "node_modules/**",
      "src-tauri/**",
      "src/types/generated/**",
    ],
  },
  js.configs.recommended,
  ...tseslint.configs.recommended,
  ...pluginVue.configs["flat/essential"],
  {
    files: ["src/**/*.ts", "src/**/*.vue"],
    languageOptions: {
      ecmaVersion: "latest",
      sourceType: "module",
      globals: {
        ...globals.browser,
        ...globals.es2022,
      },
    },
    rules: {
      // TypeScript 项目由 vue-tsc 负责类型与全局符号校验，避免 JS no-undef 误报 DOM/TS 内置类型
      "no-undef": "off",
      // 永久守卫显式 any 清零成果
      "@typescript-eslint/no-explicit-any": "error",
      // 捕获死变量/死参数，允许以下划线前缀显式标明占位参数
      "@typescript-eslint/no-unused-vars": [
        "error",
        {
          argsIgnorePattern: "^_",
          varsIgnorePattern: "^_",
          caughtErrorsIgnorePattern: "^_",
        },
      ],
      // 允许单字组件名（如 App.vue 等历史页面入口）
      "vue/multi-word-component-names": "off",
    },
  },
  {
    files: ["src/**/*.vue"],
    languageOptions: {
      parser: vueParser,
      parserOptions: {
        parser: tseslint.parser,
        extraFileExtensions: [".vue"],
        sourceType: "module",
      },
    },
  },
  {
    files: ["src/api/__tests__/contractsGuard.test.ts"],
    languageOptions: {
      globals: {
        ...globals.node,
      },
    },
  },
];
