import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { parse as parseToml } from "smol-toml";
import { Switch } from "@/components/ui/switch";

/** cc-switch 自己管理的 Codex 键：由投影写入，不能作为“额外独有字段”勾选。 */
const CODEX_OWNED_KEYS = new Set([
  "model",
  "review_model",
  "model_reasoning_effort",
  "plan_mode_reasoning_effort",
  "disable_response_storage",
  "model_provider",
  "openai_base_url",
  "base_url",
  "wire_api",
  "experimental_bearer_token",
  "model_catalog_json",
  "model_providers",
  "web_search",
  "model_context_window",
  "model_auto_compact_token_limit",
  "model_supports_reasoning_summaries",
  "model_verbosity",
]);

function formatValue(value: unknown): string {
  if (typeof value === "string") return JSON.stringify(value);
  if (Array.isArray(value)) return JSON.stringify(value);
  return String(value);
}

interface ExclusiveFieldsPanelProps {
  toml: string;
  fields: string[];
  onChange: (fields: string[]) => void;
}

/**
 * 从 TOML 里挑出“当前是全局设置、但可以改成随供应商切换”的顶层值键。
 * 勾选只记录键名；值仍然由上面的 TOML 编辑器维护。
 */
export function ExclusiveFieldsPanel({
  toml,
  fields,
  onChange,
}: ExclusiveFieldsPanelProps) {
  const { t } = useTranslation();

  const parsed = useMemo(() => {
    try {
      return parseToml(toml || "");
    } catch {
      return null;
    }
  }, [toml]);

  const candidates = useMemo(() => {
    if (!parsed) return [];
    return Object.entries(parsed)
      .filter(([key, value]) => {
        if (CODEX_OWNED_KEYS.has(key)) return false;
        // 表（features / projects / mcp_servers…）不在这里管理；数组和标量可以。
        return !(
          value !== null &&
          typeof value === "object" &&
          !Array.isArray(value)
        );
      })
      .map(([key, value]) => ({ key, preview: formatValue(value) }));
  }, [parsed]);

  const missing = useMemo(() => {
    if (!parsed) return [];
    const present = new Set(candidates.map((entry) => entry.key));
    return fields.filter(
      (key) => !CODEX_OWNED_KEYS.has(key) && !present.has(key),
    );
  }, [candidates, fields, parsed]);

  const toggle = (key: string, enabled: boolean) => {
    onChange(
      enabled
        ? Array.from(new Set([...fields, key]))
        : fields.filter((entry) => entry !== key),
    );
  };

  return (
    <div className="rounded-md border border-border bg-subtle p-3 space-y-2">
      <div className="space-y-1">
        <p className="text-sm font-medium">
          {t("codexConfig.exclusiveFieldsTitle", {
            defaultValue: "随供应商切换的字段",
          })}
        </p>
        <p className="text-xs text-fg-2">
          {t("codexConfig.exclusiveFieldsHint", {
            defaultValue:
              "勾选后，切到这个供应商时写入；切走时如果值没被手动改过就删除。未勾选的字段仍是 Codex 全局设置。",
          })}
        </p>
      </div>

      {candidates.length > 0 && (
        <div className="space-y-1.5">
          {candidates.map((entry) => (
            <div
              key={entry.key}
              className="flex items-center justify-between gap-3 rounded border border-border px-2 py-1.5"
            >
              <code className="min-w-0 truncate text-xs text-fg-1">
                {entry.key} = {entry.preview}
              </code>
              <Switch
                checked={fields.includes(entry.key)}
                onCheckedChange={(enabled) => toggle(entry.key, enabled)}
                aria-label={entry.key}
              />
            </div>
          ))}
        </div>
      )}

      {missing.length > 0 && (
        <div className="space-y-1.5">
          <p className="text-xs text-warning-text">
            {t("codexConfig.exclusiveFieldsMissing", {
              defaultValue: "已勾选但 TOML 里没有这些字段：{{fields}}",
              fields: missing.join(", "),
            })}
          </p>
          {missing.map((key) => (
            <div
              key={key}
              className="flex items-center justify-between gap-3 rounded border border-border px-2 py-1.5"
            >
              <code className="min-w-0 truncate text-xs text-warning-text">
                {key}
              </code>
              <Switch
                checked
                onCheckedChange={(enabled) => toggle(key, enabled)}
                aria-label={key}
              />
            </div>
          ))}
        </div>
      )}

      {candidates.length === 0 && missing.length === 0 && (
        <p className="text-xs text-fg-2">
          {t("codexConfig.exclusiveFieldsEmpty", {
            defaultValue: "在 TOML 里写一个顶层字段后，这里会出现可勾选项。",
          })}
        </p>
      )}
    </div>
  );
}
