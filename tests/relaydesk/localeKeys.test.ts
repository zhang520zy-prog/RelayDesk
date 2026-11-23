import { readFileSync, readdirSync, statSync } from "node:fs";
import { join, relative } from "node:path";
import { describe, expect, it } from "vitest";
import zh from "@/relaydesk/locales/zh.json";
import en from "@/relaydesk/locales/en.json";

// 防漏键：src/relaydesk 里每个字面量 t("key") 都必须在 zh 和 en 里存在。
// 漏键时 i18next 会把原始键名直接显示在界面上（曾出现过账户菜单显示 "viewAccount"）。
// 动态拼接的键（t(`foo_${x}`)）不在此检查范围内。

const ROOT = join(__dirname, "../../src/relaydesk");

function sourceFiles(dir: string): string[] {
  return readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) return sourceFiles(path);
    return /\.tsx?$/.test(name) ? [path] : [];
  });
}

// 匹配 t("key") / t('key') 及 t("key", {...})；排除 xt("...") / .get("...") 等
const CALL = /(?<![\w.$])t\(\s*(["'])([A-Za-z0-9_.-]+)\1/g;

function usedKeys(): Map<string, string> {
  const keys = new Map<string, string>();
  for (const file of sourceFiles(ROOT)) {
    const text = readFileSync(file, "utf8");
    for (const m of text.matchAll(CALL)) {
      if (!keys.has(m[2])) keys.set(m[2], relative(ROOT, file));
    }
  }
  return keys;
}

const has = (dict: Record<string, unknown>, key: string) =>
  Object.prototype.hasOwnProperty.call(dict, key);

describe("relaydesk locale keys", () => {
  const keys = usedKeys();

  it("finds translation calls to check", () => {
    expect(keys.size).toBeGreaterThan(100);
  });

  it("every literal t() key exists in zh.json", () => {
    const missing = [...keys]
      .filter(([k]) => !has(zh, k))
      .map(([k, f]) => `${k} (${f})`);
    expect(missing).toEqual([]);
  });

  it("every literal t() key exists in en.json", () => {
    const missing = [...keys]
      .filter(([k]) => !has(en, k))
      .map(([k, f]) => `${k} (${f})`);
    expect(missing).toEqual([]);
  });

  it("zh and en define the same keys", () => {
    const zhKeys = Object.keys(zh);
    const enKeys = Object.keys(en);
    expect(zhKeys.filter((k) => !has(en, k))).toEqual([]);
    expect(enKeys.filter((k) => !has(zh, k))).toEqual([]);
  });
});
