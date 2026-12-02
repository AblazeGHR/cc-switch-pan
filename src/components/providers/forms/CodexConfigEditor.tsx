import React from "react";
import { useTranslation } from "react-i18next";
import { CodexAuthSection, CodexConfigSection } from "./CodexConfigSections";
import type { ProviderEditorInactiveField } from "@/lib/api/providers";

interface CodexConfigEditorProps {
  authValue: string;

  configValue: string;

  providerName?: string;

  showRemoteCompaction?: boolean;

  isProxyTakeover?: boolean;

  onAuthChange: (value: string) => void;

  onConfigChange: (value: string) => void;

  onAuthBlur?: () => void;

  authError: string;

  configError: string; // config.toml 错误提示

  /** 行里保存着、但不随切换生效的全局设置。 */
  inactiveFields?: ProviderEditorInactiveField[];

  /** 额外声明为“随供应商切换”的顶层 TOML 键（只存键名，值在 config 里）。 */
  exclusiveFields?: string[];

  onExclusiveFieldsChange?: (fields: string[]) => void;
}

const CodexConfigEditor: React.FC<CodexConfigEditorProps> = ({
  authValue,
  configValue,
  providerName,
  showRemoteCompaction,
  isProxyTakeover = false,
  onAuthChange,
  onConfigChange,
  onAuthBlur,
  authError,
  configError,
  inactiveFields,
  exclusiveFields = [],
  onExclusiveFieldsChange,
}) => {
  const { t } = useTranslation();

  return (
    <div className="space-y-6">
      {isProxyTakeover && (
        <div className="p-3 bg-warning-soft border border-transparent rounded-lg">
          <p className="text-xs text-warning-text">
            {t("codexConfig.proxyTakeoverStorageNotice")}
          </p>
        </div>
      )}

      {/* Auth JSON Section */}
      <CodexAuthSection
        value={authValue}
        onChange={onAuthChange}
        onBlur={onAuthBlur}
        error={authError}
        isProxyTakeover={isProxyTakeover}
      />

      {/* Config TOML Section */}
      <CodexConfigSection
        value={configValue}
        onChange={onConfigChange}
        providerName={providerName}
        showRemoteCompaction={showRemoteCompaction}
        configError={configError}
        isProxyTakeover={isProxyTakeover}
        inactiveFields={inactiveFields}
        exclusiveFields={exclusiveFields}
        onExclusiveFieldsChange={onExclusiveFieldsChange}
      />
    </div>
  );
};

export default CodexConfigEditor;
