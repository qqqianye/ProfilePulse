import React, { useState } from 'react';
import { AppWindow, Lock, Plus, Trash2, Unlock, X } from 'lucide-react';
import { api } from '../lib/api';
import type { AppConfig, AppRule, MatchType, RuleBinding } from '../types';
import { ProcessPickerModal } from './ProcessPickerModal';

interface RulesViewProps {
  config: AppConfig;
  lockedRuleId: string | null;
  onSetLockedRule: (ruleId: string | null) => void;
  onConfigChange: (cfg: AppConfig) => void;
  onToast: (msg: string, isError?: boolean) => void;
}

export const RulesView: React.FC<RulesViewProps> = ({
  config,
  lockedRuleId,
  onSetLockedRule,
  onConfigChange,
  onToast,
}) => {
  const [pickerTarget, setPickerTarget] = useState<'primary' | 'extra' | null>(null);
  const [editingRule, setEditingRule] = useState<AppRule | null>(null);
  const [extraInput, setExtraInput] = useState('');
  const bindableDevices = config.devices.filter((d) => Object.keys(d.actions).length > 0);

  const openNewRule = () => {
    const firstDevice = bindableDevices[0];
    const defaultBinding: RuleBinding[] = firstDevice
      ? [{ deviceId: firstDevice.deviceId, actionId: Object.keys(firstDevice.actions)[0] }]
      : [];
    setEditingRule({
      id: `rule_${Date.now()}`,
      name: '',
      matchType: 'processName',
      pattern: '',
      extraPatterns: [],
      windowTitleContains: '',
      enabled: true,
      bindings: defaultBinding,
    });
    setExtraInput('');
  };

  const openEditRule = (rule: AppRule) => {
    setEditingRule({
      ...rule,
      extraPatterns: [...(rule.extraPatterns ?? [])],
      windowTitleContains: rule.windowTitleContains ?? '',
    });
    setExtraInput('');
  };

  const appendExtraPattern = (
    raw: string,
    opts: { clearInput?: boolean; notifyDuplicate?: boolean } = {}
  ) => {
    if (!editingRule) return;
    const { clearInput = true, notifyDuplicate = false } = opts;
    const val = raw.trim();
    if (!val) {
      if (clearInput) setExtraInput('');
      return;
    }
    const current = editingRule.extraPatterns ?? [];
    const dup =
      editingRule.pattern.trim().toLowerCase() === val.toLowerCase() ||
      current.some((item) => item.toLowerCase() === val.toLowerCase());
    if (dup) {
      if (notifyDuplicate) {
        onToast(`进程 ${val} 已在当前规则中`);
      }
      if (clearInput) setExtraInput('');
      return;
    }
    setEditingRule({
      ...editingRule,
      extraPatterns: [...current, val],
    });
    if (clearInput) setExtraInput('');
  };

  const removeExtraPattern = (target: string) => {
    if (!editingRule) return;
    setEditingRule({
      ...editingRule,
      extraPatterns: (editingRule.extraPatterns ?? []).filter((item) => item !== target),
    });
  };

  const handleSaveRule = async () => {
    if (!editingRule) return;
    if (!editingRule.name.trim() || !editingRule.pattern.trim()) {
      onToast('请填写规则名称与匹配进程', true);
      return;
    }
    const cleanBindings = editingRule.bindings.filter((b) => b.deviceId && b.actionId);
    if (cleanBindings.length === 0) {
      onToast('请至少绑定一个设备动作', true);
      return;
    }
    const seenDevices = new Set<string>();
    for (const b of cleanBindings) {
      if (seenDevices.has(b.deviceId)) {
        onToast('同一条规则中每个设备只能绑定一个动作', true);
        return;
      }
      seenDevices.add(b.deviceId);
    }

    const primaryPattern = editingRule.pattern.trim();
    const seenExtras = new Set<string>([primaryPattern.toLowerCase()]);
    const dedupedExtras: string[] = [];
    for (const raw of [...(editingRule.extraPatterns ?? []), extraInput]) {
      const trimmed = raw.trim();
      if (!trimmed) continue;
      const lower = trimmed.toLowerCase();
      if (seenExtras.has(lower)) continue;
      seenExtras.add(lower);
      dedupedExtras.push(trimmed);
    }

    try {
      const cfg = await api.upsertRule({
        ...editingRule,
        name: editingRule.name.trim(),
        pattern: primaryPattern,
        extraPatterns: dedupedExtras,
        windowTitleContains: (editingRule.windowTitleContains ?? '').trim(),
        bindings: cleanBindings,
      });
      onConfigChange(cfg);
      setEditingRule(null);
      setExtraInput('');
      onToast('规则已保存');
    } catch (e) {
      onToast(String(e), true);
    }
  };

  const handleToggleRule = async (rule: AppRule) => {
    try {
      const cfg = await api.upsertRule({ ...rule, enabled: !rule.enabled });
      onConfigChange(cfg);
    } catch (e) {
      onToast(String(e), true);
    }
  };

  const handleDeleteRule = async (ruleId: string) => {
    try {
      const cfg = await api.deleteRule(ruleId);
      onConfigChange(cfg);
      onToast('规则已删除');
    } catch (e) {
      onToast(String(e), true);
    }
  };

  const getDeviceName = (deviceId: string) =>
    config.devices.find((d) => d.deviceId === deviceId)?.name ?? deviceId;

  const unboundDevices = editingRule
    ? bindableDevices.filter(
        (d) => !editingRule.bindings.some((b) => b.deviceId === d.deviceId)
      )
    : [];

  return (
    <div className="space-y-6">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold tracking-tight text-slate-900">应用规则</h1>
          <p className="mt-1 text-xs text-slate-500">
            按前台进程名或完整路径触发切换，支持多进程与窗口标题过滤；各设备默认回退配置可在「设备与动作」页单独设置
          </p>
        </div>
        <button
          onClick={openNewRule}
          disabled={bindableDevices.length === 0}
          className="flex items-center gap-1.5 rounded-lg bg-blue-600 px-3.5 py-2 text-xs font-medium text-white hover:bg-blue-700 disabled:opacity-40"
        >
          <Plus className="h-3.5 w-3.5" />
          新建规则
        </button>
      </div>

      {/* Application Rules List */}
      <section className="space-y-2.5">
        <div className="text-xs font-semibold text-slate-600">
          应用规则列表（{config.rules.length}）
        </div>
        {config.rules.length === 0 ? (
          <div className="rounded-xl border border-dashed border-slate-300 bg-white p-8 text-center text-xs text-slate-500">
            暂无应用规则，点击右上角「新建规则」添加。
          </div>
        ) : (
          <div className="space-y-2.5">
            {config.rules.map((rule) => {
              const isLocked = lockedRuleId === rule.id;
              const needsBinding = rule.bindings.length === 0;
              const extraCount = rule.extraPatterns?.length ?? 0;
              const titleFilter = rule.windowTitleContains?.trim() ?? '';
              return (
                <div
                  key={rule.id}
                  className={`flex flex-wrap items-center justify-between gap-3 rounded-xl border bg-white p-4 shadow-sm ${
                    isLocked
                      ? 'border-blue-300 ring-1 ring-blue-200'
                      : rule.enabled
                      ? 'border-slate-200'
                      : 'border-slate-200/70 opacity-60'
                  }`}
                >
                  <div className="min-w-0 space-y-1.5">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="text-sm font-semibold text-slate-900">{rule.name}</span>
                      <span className="rounded bg-slate-100 px-1.5 py-0.5 font-mono text-[10px] text-slate-600">
                        {rule.matchType === 'processName' ? '进程名' : '完整路径'}
                      </span>
                      <span className="select-text truncate font-mono text-xs text-blue-700">
                        {rule.pattern}
                      </span>
                      {extraCount > 0 && (
                        <span
                          className="rounded bg-slate-100 px-1.5 py-0.5 text-[10px] text-slate-600"
                          title={rule.extraPatterns?.join(', ')}
                        >
                          +{extraCount} 个附加进程
                        </span>
                      )}
                      {titleFilter && (
                        <span className="rounded bg-violet-50 px-1.5 py-0.5 text-[10px] text-violet-700 ring-1 ring-violet-200">
                          标题包含: {titleFilter}
                        </span>
                      )}
                    </div>
                    <div className="flex flex-wrap gap-1.5">
                      {needsBinding && (
                        <span className="text-[11px] text-slate-500">请编辑规则并添加设备动作</span>
                      )}
                      {rule.bindings.map((b, idx) => (
                        <span
                          key={idx}
                          className="rounded-md bg-blue-50 px-2 py-0.5 text-[11px] text-blue-700 ring-1 ring-blue-200"
                        >
                          {getDeviceName(b.deviceId)} → <span className="font-mono">{b.actionId}</span>
                        </span>
                      ))}
                    </div>
                  </div>

                  <div className="flex items-center gap-2">
                    <button
                      onClick={() => onSetLockedRule(isLocked ? null : rule.id)}
                      disabled={needsBinding && !isLocked}
                      className={`flex items-center gap-1 rounded-lg px-2.5 py-1 text-xs font-medium ring-1 disabled:opacity-40 ${
                        isLocked
                          ? 'bg-blue-600 text-white ring-blue-600 hover:bg-blue-700'
                          : 'bg-white text-slate-700 ring-slate-300 hover:bg-slate-50'
                      }`}
                      title={isLocked ? '点击解除锁定，恢复自动切换' : '锁定为此规则，切换窗口时保持不变'}
                    >
                      {isLocked ? (
                        <>
                          <Unlock className="h-3 w-3" />
                          已锁定
                        </>
                      ) : (
                        <>
                          <Lock className="h-3 w-3" />
                          锁定
                        </>
                      )}
                    </button>
                    <button
                      onClick={() => handleToggleRule(rule)}
                      disabled={needsBinding && !rule.enabled}
                      className={`rounded-lg px-2.5 py-1 text-xs font-medium ring-1 disabled:opacity-40 ${
                        rule.enabled
                          ? 'bg-emerald-50 text-emerald-700 ring-emerald-200 hover:bg-emerald-100'
                          : 'bg-slate-100 text-slate-600 ring-slate-200 hover:bg-slate-200'
                      }`}
                    >
                      {rule.enabled ? '已启用' : '已停用'}
                    </button>
                    <button
                      onClick={() => openEditRule(rule)}
                      className="rounded-lg bg-white px-2.5 py-1 text-xs text-slate-700 ring-1 ring-slate-300 hover:bg-slate-50"
                    >
                      编辑
                    </button>
                    <button
                      onClick={() => handleDeleteRule(rule.id)}
                      className="rounded-lg p-1.5 text-slate-400 hover:bg-rose-50 hover:text-rose-600"
                      title="删除规则"
                    >
                      <Trash2 className="h-4 w-4" />
                    </button>
                  </div>
                </div>
              );
            })}
          </div>
        )}
      </section>

      {/* Rule Editor Modal */}
      {editingRule && (
        <div className="fixed inset-0 z-40 flex items-center justify-center bg-slate-900/40 p-4 backdrop-blur-sm">
          <div className="max-h-[90vh] w-full max-w-xl space-y-4 overflow-y-auto rounded-2xl border border-slate-200 bg-white p-5 shadow-xl">
            <div className="text-sm font-semibold text-slate-900">编辑应用规则</div>

            <div className="grid grid-cols-2 gap-3">
              <div>
                <label className="mb-1 block text-xs text-slate-600">规则名称</label>
                <input
                  value={editingRule.name}
                  onChange={(e) => setEditingRule({ ...editingRule, name: e.target.value })}
                  placeholder="例如：场景 A / 工作模式"
                  className="w-full rounded-lg border border-slate-300 bg-white px-3 py-2 text-xs text-slate-900 outline-none focus:border-blue-500"
                />
              </div>
              <div>
                <label className="mb-1 block text-xs text-slate-600">匹配方式</label>
                <select
                  value={editingRule.matchType}
                  onChange={(e) =>
                    setEditingRule({ ...editingRule, matchType: e.target.value as MatchType })
                  }
                  className="w-full rounded-lg border border-slate-300 bg-white px-3 py-2 text-xs text-slate-900 outline-none focus:border-blue-500"
                >
                  <option value="processName">按进程名（推荐）</option>
                  <option value="fullPath">按完整可执行文件路径</option>
                </select>
              </div>
            </div>

            <div>
              <label className="mb-1 block text-xs text-slate-600">目标进程</label>
              <div className="flex gap-2">
                <input
                  value={editingRule.pattern}
                  onChange={(e) => setEditingRule({ ...editingRule, pattern: e.target.value })}
                  placeholder={
                    editingRule.matchType === 'processName'
                      ? '输入进程名，例如 app.exe'
                      : '输入完整路径，例如 C:\\Program Files\\App\\app.exe'
                  }
                  className="flex-1 rounded-lg border border-slate-300 bg-white px-3 py-2 font-mono text-xs text-slate-900 outline-none focus:border-blue-500"
                />
                <button
                  onClick={() => setPickerTarget('primary')}
                  className="flex shrink-0 items-center gap-1.5 rounded-lg bg-slate-100 px-3 py-2 text-xs font-medium text-slate-700 ring-1 ring-slate-300 hover:bg-slate-200"
                >
                  <AppWindow className="h-3.5 w-3.5" />
                  从运行中选择
                </button>
              </div>
            </div>

            {/* Extra Processes - full width row with chips + single-line input + picker */}
            <div className="space-y-2">
              <label className="block text-xs text-slate-600">
                附加进程 / 路径（可选，供启动器与主程序共用同一规则）
              </label>

              {(editingRule.extraPatterns?.length ?? 0) > 0 && (
                <div className="flex flex-wrap gap-1.5">
                  {editingRule.extraPatterns?.map((item) => (
                    <span
                      key={item}
                      className="inline-flex items-center gap-1.5 rounded-lg bg-slate-100 px-2.5 py-1 font-mono text-xs text-slate-700 ring-1 ring-slate-200"
                    >
                      <span className="max-w-xs truncate">{item}</span>
                      <button
                        onClick={() => removeExtraPattern(item)}
                        className="text-slate-400 hover:text-rose-600"
                        title="移除"
                      >
                        <X className="h-3 w-3" />
                      </button>
                    </span>
                  ))}
                </div>
              )}

              <div className="flex gap-2">
                <input
                  value={extraInput}
                  onChange={(e) => setExtraInput(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter' && !e.nativeEvent.isComposing) {
                      e.preventDefault();
                      appendExtraPattern(extraInput, { clearInput: true, notifyDuplicate: true });
                    }
                  }}
                  placeholder={
                    editingRule.matchType === 'processName'
                      ? '输入附加进程名后回车或点添加，例如 app-win64.exe'
                      : '输入附加完整路径后回车或点添加'
                  }
                  className="flex-1 rounded-lg border border-slate-300 bg-white px-3 py-2 font-mono text-xs text-slate-900 outline-none focus:border-blue-500"
                />
                <button
                  onClick={() =>
                    appendExtraPattern(extraInput, { clearInput: true, notifyDuplicate: true })
                  }
                  className="flex shrink-0 items-center gap-1 rounded-lg bg-slate-100 px-3 py-2 text-xs font-medium text-slate-700 ring-1 ring-slate-300 hover:bg-slate-200"
                >
                  <Plus className="h-3.5 w-3.5" />
                  添加
                </button>
                <button
                  onClick={() => setPickerTarget('extra')}
                  className="flex shrink-0 items-center gap-1.5 rounded-lg bg-slate-100 px-3 py-2 text-xs font-medium text-slate-700 ring-1 ring-slate-300 hover:bg-slate-200"
                >
                  <AppWindow className="h-3.5 w-3.5" />
                  从运行中选择
                </button>
              </div>
            </div>

            {/* Window Title Filter - separate full width row */}
            <div>
              <label className="mb-1 block text-xs text-slate-600">窗口标题包含（可选）</label>
              <input
                value={editingRule.windowTitleContains ?? ''}
                onChange={(e) =>
                  setEditingRule({ ...editingRule, windowTitleContains: e.target.value })
                }
                placeholder="留空则匹配该进程的所有窗口"
                className="w-full rounded-lg border border-slate-300 bg-white px-3 py-2 text-xs text-slate-900 outline-none focus:border-blue-500"
              />
              <p className="mt-1 text-[11px] text-slate-400">
                填写后仅当窗口标题包含该关键词时触发，匹配优先级高于未限标题的普通规则
              </p>
            </div>

            <div className="space-y-2">
              <div className="flex items-center justify-between">
                <label className="text-xs font-medium text-slate-700">
                  绑定设备动作（每个设备仅可绑定一个动作）
                </label>
                <button
                  onClick={() => {
                    const nextDev = unboundDevices[0];
                    if (!nextDev) return;
                    setEditingRule({
                      ...editingRule,
                      bindings: [
                        ...editingRule.bindings,
                        {
                          deviceId: nextDev.deviceId,
                          actionId: Object.keys(nextDev.actions)[0] ?? '',
                        },
                      ],
                    });
                  }}
                  disabled={unboundDevices.length === 0}
                  className="text-xs text-blue-600 hover:text-blue-700 disabled:cursor-not-allowed disabled:text-slate-400"
                >
                  {unboundDevices.length > 0 ? '+ 添加设备动作' : '暂无可添加的设备动作'}
                </button>
              </div>

              <div className="space-y-2">
                {editingRule.bindings.map((binding, idx) => {
                  const otherBoundIds = new Set(
                    editingRule.bindings
                      .filter((_, i) => i !== idx)
                      .map((b) => b.deviceId)
                  );
                  const selectableDevices = bindableDevices.filter(
                    (d) => d.deviceId === binding.deviceId || !otherBoundIds.has(d.deviceId)
                  );
                  const dev = config.devices.find((d) => d.deviceId === binding.deviceId);
                  const actions = dev ? Object.keys(dev.actions) : [];
                  return (
                    <div key={idx} className="grid grid-cols-12 items-center gap-2">
                      <select
                        value={binding.deviceId}
                        onChange={(e) => {
                          const nextDev = config.devices.find((d) => d.deviceId === e.target.value);
                          const copy = [...editingRule.bindings];
                          copy[idx] = {
                            deviceId: e.target.value,
                            actionId: nextDev ? Object.keys(nextDev.actions)[0] ?? '' : '',
                          };
                          setEditingRule({ ...editingRule, bindings: copy });
                        }}
                        className="col-span-5 rounded-lg border border-slate-300 bg-white px-2.5 py-2 text-xs text-slate-800 outline-none focus:border-blue-500"
                      >
                        {selectableDevices.map((d) => (
                          <option key={d.deviceId} value={d.deviceId}>
                            {d.name}
                          </option>
                        ))}
                      </select>
                      <select
                        value={binding.actionId}
                        onChange={(e) => {
                          const copy = [...editingRule.bindings];
                          copy[idx] = { ...binding, actionId: e.target.value };
                          setEditingRule({ ...editingRule, bindings: copy });
                        }}
                        className="col-span-6 rounded-lg border border-slate-300 bg-white px-2.5 py-2 font-mono text-xs text-slate-800 outline-none focus:border-blue-500"
                      >
                        {actions.map((a) => (
                          <option key={a} value={a}>
                            {a}
                          </option>
                        ))}
                      </select>
                      <button
                        onClick={() =>
                          setEditingRule({
                            ...editingRule,
                            bindings: editingRule.bindings.filter((_, i) => i !== idx),
                          })
                        }
                        className="col-span-1 flex justify-end text-slate-400 hover:text-rose-600"
                      >
                        <Trash2 className="h-4 w-4" />
                      </button>
                    </div>
                  );
                })}
              </div>
            </div>

            <div className="flex justify-end gap-2 pt-2">
              <button
                onClick={() => {
                  setEditingRule(null);
                  setExtraInput('');
                }}
                className="rounded-lg px-3.5 py-2 text-xs text-slate-600 hover:bg-slate-100"
              >
                取消
              </button>
              <button
                onClick={handleSaveRule}
                className="rounded-lg bg-blue-600 px-4 py-2 text-xs font-medium text-white hover:bg-blue-700"
              >
                保存规则
              </button>
            </div>
          </div>
        </div>
      )}

      {pickerTarget && editingRule && (
        <ProcessPickerModal
          onClose={() => setPickerTarget(null)}
          onSelect={(app) => {
            const value = editingRule.matchType === 'fullPath' ? app.exePath : app.processName;
            if (pickerTarget === 'primary') {
              setEditingRule({
                ...editingRule,
                name: editingRule.name || app.processName.replace(/\.exe$/i, ''),
                pattern: value,
              });
            } else if (!value.trim()) {
              onToast('无法获取该进程的完整路径', true);
            } else {
              appendExtraPattern(value, { clearInput: false, notifyDuplicate: true });
            }
            setPickerTarget(null);
          }}
        />
      )}
    </div>
  );
};
