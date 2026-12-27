import React, { useEffect, useState } from 'react';
import {
  AlertTriangle,
  CheckCircle2,
  ExternalLink,
  Globe,
  Play,
  Radio,
  RotateCcw,
  ShieldCheck,
  X,
} from 'lucide-react';
import { api } from '../lib/api';
import type { DeviceConfig, HidMatcher, RecordedSequence, SnifferStatusSnapshot } from '../types';

interface SnifferWizardModalProps {
  devices: DeviceConfig[];
  onClose: () => void;
  onSaveDevice: (device: DeviceConfig) => Promise<void>;
  onToast: (msg: string, isError?: boolean) => void;
}

const RECENT_URLS_KEY = 'profilepulse_recent_driver_urls';

function loadRecentUrls(): string[] {
  try {
    const raw = window.localStorage.getItem(RECENT_URLS_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    return Array.isArray(parsed) ? parsed.filter((u) => typeof u === 'string').slice(0, 5) : [];
  } catch {
    return [];
  }
}

function saveRecentUrl(url: string): string[] {
  const cleaned = url.trim();
  if (!cleaned) return loadRecentUrls();
  const next = [cleaned, ...loadRecentUrls().filter((u) => u !== cleaned)].slice(0, 5);
  try {
    window.localStorage.setItem(RECENT_URLS_KEY, JSON.stringify(next));
  } catch {
    // ignore storage quota errors
  }
  return next;
}

const INITIAL_STATUS: SnifferStatusSnapshot = {
  phase: 'idle',
  bridgeConnected: false,
  webHidAvailable: false,
  baselineNoiseCount: 0,
  capturedCount: 0,
  totalSeenPackets: 0,
  recentPackets: [],
  result: null,
  verifyDiff: null,
};

function hidNumber(input: string): number {
  const value = input.trim();
  // 与配置解析一致，纯数字按十进制读，0x 前缀和带字母的值按十六进制读。
  if (/^\+?\d+$/.test(value)) return Number(value);
  const hex = value.replace(/^0x/i, '').replace(/^\+/, '');
  return /^[0-9a-f]+$/i.test(hex) ? Number(`0x${hex}`) : NaN;
}

function matchesRecording(matcher: HidMatcher, result: RecordedSequence): boolean {
  return (
    hidNumber(matcher.vid) === hidNumber(result.vendorId) &&
    hidNumber(matcher.pid) === hidNumber(result.productId) &&
    hidNumber(matcher.usagePage) === hidNumber(result.usagePage) &&
    hidNumber(matcher.usage) === hidNumber(result.usage)
  );
}

export const SnifferWizardModal: React.FC<SnifferWizardModalProps> = ({
  devices,
  onClose,
  onSaveDevice,
  onToast,
}) => {
  const [recentUrls, setRecentUrls] = useState<string[]>(() => loadRecentUrls());
  const [url, setUrl] = useState(() => loadRecentUrls()[0] ?? '');
  const [browserOpen, setBrowserOpen] = useState(false);
  const [status, setStatus] = useState<SnifferStatusSnapshot>(INITIAL_STATUS);
  const [manualDeviceId, setManualDeviceId] = useState<string | null>(null);
  const [newDeviceNameInput, setNewDeviceNameInput] = useState<string | null>(null);
  const [transportLabel, setTransportLabel] = useState('2.4g');
  const [actionNameInput, setActionNameInput] = useState<string | null>(null);
  const [confirmedOverwrite, setConfirmedOverwrite] = useState<string | null>(null);
  const [testing, setTesting] = useState(false);
  const [saving, setSaving] = useState(false);

  const result = status.result;
  const matchedDevice =
    result && devices.find((device) => device.matchers.some((m) => matchesRecording(m, result)));
  const targetDeviceId = manualDeviceId ?? matchedDevice?.deviceId ?? '';
  const targetDevice = devices.find((d) => d.deviceId === targetDeviceId);
  const newDeviceName = newDeviceNameInput ?? (result?.productName || '外设设备');
  let profileNumber = 1;
  while (
    targetDevice &&
    Object.prototype.hasOwnProperty.call(targetDevice.actions, `profile_${profileNumber}`)
  ) {
    profileNumber += 1;
  }
  const actionName = actionNameInput ?? `profile_${profileNumber}`;
  const cleanAction = actionName.trim();
  const overwriteKey =
    targetDevice && Object.prototype.hasOwnProperty.call(targetDevice.actions, cleanAction)
      ? JSON.stringify([targetDeviceId, cleanAction])
      : null;
  const needsOverwriteConfirmation = overwriteKey !== null && overwriteKey !== confirmedOverwrite;

  const handleCloseModal = () => {
    api.closeSnifferBrowser().catch(() => {});
    api.snifferReset().catch(() => {});
    onClose();
  };

  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | undefined;

    // Always start with a clean sniffer session whenever the wizard opens.
    api
      .snifferReset()
      .then((snap) => {
        if (active) setStatus(snap);
      })
      .catch(() => {});
    api
      .isSnifferBrowserOpen()
      .then((open) => {
        if (active) setBrowserOpen(open);
      })
      .catch(() => {});

    api
      .onSnifferUpdated(() => {
        api
          .snifferGetStatus()
          .then((snap) => {
            if (active) setStatus(snap);
          })
          .catch(() => {});
        api
          .isSnifferBrowserOpen()
          .then((open) => {
            if (active) setBrowserOpen(open);
          })
          .catch(() => {});
      })
      .then((fn) => {
        if (active) {
          unlisten = fn;
        } else {
          fn();
        }
      })
      .catch(() => {});

    const poll = window.setInterval(() => {
      api
        .snifferGetStatus()
        .then((snap) => {
          if (active) setStatus(snap);
        })
        .catch(() => {});
      api
        .isSnifferBrowserOpen()
        .then((open) => {
          if (active) setBrowserOpen(open);
        })
        .catch(() => {});
    }, 500);

    return () => {
      active = false;
      window.clearInterval(poll);
      unlisten?.();
      api.closeSnifferBrowser().catch(() => {});
      api.snifferReset().catch(() => {});
    };
  }, []);

  const handleOpenBrowser = async () => {
    const trimmed = url.trim();
    if (!trimmed) {
      onToast('请先输入外设网页驱动网址', true);
      return;
    }
    const normalized = /^https?:\/\//i.test(trimmed) ? trimmed : `https://${trimmed}`;
    try {
      await api.openSnifferBrowser(normalized);
      setUrl(normalized);
      setRecentUrls(saveRecentUrl(normalized));
      setBrowserOpen(true);
      onToast('抓包浏览器已打开，请先在网页中连接设备');
    } catch (e) {
      onToast(String(e), true);
    }
  };

  const handleCloseBrowser = async () => {
    try {
      await api.closeSnifferBrowser();
      setBrowserOpen(false);
    } catch (e) {
      onToast(String(e), true);
    }
  };

  const handleStartRecord = async (isVerify: boolean) => {
    try {
      const snap = await api.snifferStartRecording(isVerify);
      setConfirmedOverwrite(null);
      setStatus(snap);
    } catch (e) {
      onToast(String(e), true);
    }
  };

  const handleSelectRawPacket = async (id: number) => {
    try {
      const snap = await api.snifferSelectRecentPacket(id);
      setConfirmedOverwrite(null);
      setStatus(snap);
      onToast('已选用该报文');
    } catch (e) {
      onToast(String(e), true);
    }
  };

  const handleSafeTestReplay = async () => {
    if (!status.result) return;
    setTesting(true);
    try {
      if (browserOpen) {
        await api.closeSnifferBrowser();
        setBrowserOpen(false);
        await new Promise((r) => setTimeout(r, 350));
      }
      const msg = await api.testRawPackets({
        vid: status.result.vendorId,
        pid: status.result.productId,
        usagePage: status.result.usagePage,
        usage: status.result.usage,
        packets: status.result.packets,
      });
      onToast(msg);
    } catch (e) {
      onToast(String(e), true);
    } finally {
      setTesting(false);
    }
  };

  const handleSaveAction = async () => {
    if (!result || needsOverwriteConfirmation) return;
    if (!cleanAction) {
      onToast('请输入动作名称', true);
      return;
    }
    setSaving(true);
    try {
      const newMatcher = {
        transport: transportLabel.trim() || '2.4g',
        vid: result.vendorId,
        pid: result.productId,
        usagePage: result.usagePage,
        usage: result.usage,
      };

      let updated: DeviceConfig;
      if (!targetDeviceId) {
        const name = newDeviceName.trim() || result.productName || '外设设备';
        const slug = name
          .toLowerCase()
          .replace(/[^a-z0-9]+/g, '_')
          .replace(/^_|_$/g, '');
        const baseId = `${slug || 'device'}_${Date.now().toString(36)}`;
        let deviceId = baseId;
        let suffix = 2;
        while (devices.some((d) => d.deviceId === deviceId)) {
          deviceId = `${baseId}_${suffix++}`;
        }
        updated = {
          deviceId,
          name,
          matchers: [newMatcher],
          actions: { [cleanAction]: result.packets },
        };
      } else {
        if (!targetDevice) throw new Error('未找到目标设备');
        const hasMatcher = targetDevice.matchers.some((m) => matchesRecording(m, result));
        updated = {
          ...targetDevice,
          matchers: hasMatcher ? targetDevice.matchers : [...targetDevice.matchers, newMatcher],
          actions: { ...targetDevice.actions, [cleanAction]: result.packets },
        };
      }

      await onSaveDevice(updated);
      onToast(`已保存动作「${cleanAction}」`);
      handleCloseModal();
    } catch (e) {
      onToast(String(e), true);
    } finally {
      setSaving(false);
    }
  };

  const phaseBanner = () => {
    switch (status.phase) {
      case 'samplingBaseline':
        return {
          cls: 'border-amber-200 bg-amber-50 text-amber-800',
          text: `步骤 1/2：正在采样背景心跳报文（1.5 秒），请先不要操作网页（已过滤 ${status.baselineNoiseCount} 类）`,
        };
      case 'waitingForAction':
        return {
          cls: 'border-blue-200 bg-blue-50 text-blue-800',
          text: '步骤 2/2：现在请在网页驱动中点击目标切换按钮，程序会自动截取 300ms 内的控制报文',
        };
      case 'capturingWindow':
        return {
          cls: 'border-emerald-200 bg-emerald-50 text-emerald-800',
          text: `正在截取报文（已捕获 ${status.capturedCount} 条），即将自动完成...`,
        };
      case 'completed':
        return {
          cls: 'border-emerald-200 bg-emerald-50 text-emerald-800',
          text: '录制完成，下方可验证稳定性、测试发送并保存。',
        };
      default:
        return {
          cls: 'border-slate-200 bg-slate-50 text-slate-600',
          text: '打开外设网页驱动并连接设备后，点击「开始录制」捕获切换报文。',
        };
    }
  };

  const banner = phaseBanner();

  return (
    <div className="fixed inset-0 z-40 flex items-center justify-center bg-slate-900/40 p-4 backdrop-blur-sm">
      <div className="flex max-h-[90vh] w-full max-w-2xl flex-col overflow-hidden rounded-2xl border border-slate-200 bg-white shadow-xl">
        <div className="flex items-center justify-between border-b border-slate-200 px-5 py-3.5">
          <div className="flex items-center gap-2">
            <Radio className="h-4 w-4 text-blue-600" />
            <span className="text-sm font-semibold text-slate-900">网页驱动抓包向导</span>
          </div>
          <button
            onClick={handleCloseModal}
            disabled={saving}
            aria-label="关闭抓包向导"
            className="rounded-lg p-1 text-slate-400 hover:bg-slate-100 hover:text-slate-700"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="space-y-4 overflow-y-auto p-5">
          {/* Step 1: Open Web Driver */}
          <div className="space-y-2.5">
            <div className="text-xs font-semibold text-slate-700">1. 打开外设网页驱动</div>
            <div className="flex gap-2">
              <div className="relative flex-1">
                <Globe className="pointer-events-none absolute left-3 top-2.5 h-4 w-4 text-slate-400" />
                <input
                  value={url}
                  onChange={(e) => setUrl(e.target.value)}
                  onKeyDown={(e) => e.key === 'Enter' && handleOpenBrowser()}
                  placeholder="输入外设网页驱动网址，例如 https://..."
                  className="w-full rounded-lg border border-slate-300 bg-white py-2 pl-9 pr-3 text-xs text-slate-900 outline-none focus:border-blue-500"
                />
              </div>
              <button
                onClick={handleOpenBrowser}
                className="flex items-center gap-1.5 rounded-lg bg-blue-600 px-3.5 py-2 text-xs font-medium text-white hover:bg-blue-700"
              >
                <ExternalLink className="h-3.5 w-3.5" />
                {browserOpen ? '重新打开' : '打开网页'}
              </button>
              {browserOpen && (
                <button
                  onClick={handleCloseBrowser}
                  className="rounded-lg bg-slate-100 px-3 py-2 text-xs font-medium text-slate-700 ring-1 ring-slate-300 hover:bg-slate-200"
                >
                  关闭窗口
                </button>
              )}
            </div>

            {recentUrls.length > 0 && (
              <div className="flex flex-wrap items-center gap-1.5">
                <span className="text-[11px] text-slate-400">最近使用：</span>
                {recentUrls.map((item) => (
                  <button
                    key={item}
                    onClick={() => setUrl(item)}
                    className="max-w-[220px] truncate rounded-md bg-slate-100 px-2 py-0.5 text-[11px] text-slate-600 hover:bg-slate-200"
                    title={item}
                  >
                    {item.replace(/^https?:\/\//, '')}
                  </button>
                ))}
              </div>
            )}

            <p className="text-[11px] text-slate-500">
              内置浏览器固定跟随 Windows 系统代理，仅允许 HTTPS 或本机回环地址。
            </p>
          </div>

          {/* Step 2: Record & Denoise */}
          <div className="space-y-2.5 border-t border-slate-100 pt-4">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="text-xs font-semibold text-slate-700">2. 录制切换指令</div>
              <div className="flex items-center gap-2 text-[11px]">
                <span
                  className={`inline-flex items-center gap-1 rounded-full px-2 py-0.5 ring-1 ${
                    status.bridgeConnected
                      ? 'bg-emerald-50 text-emerald-700 ring-emerald-200'
                      : 'bg-slate-100 text-slate-500 ring-slate-200'
                  }`}
                >
                  <span
                    className={`h-1.5 w-1.5 rounded-full ${
                      status.bridgeConnected ? 'bg-emerald-500' : 'bg-slate-400'
                    }`}
                  />
                  {status.bridgeConnected
                    ? status.webHidAvailable
                      ? '页面已就绪'
                      : '页面已连接（未检测到 WebHID）'
                    : '等待网页加载'}
                </span>
                <span className="font-mono text-slate-500">已收到 {status.totalSeenPackets} 包</span>
              </div>
            </div>

            <div className={`rounded-lg border px-3 py-2.5 text-xs ${banner.cls}`}>{banner.text}</div>

            <div className="flex flex-wrap items-center gap-2">
              <button
                onClick={() => handleStartRecord(false)}
                disabled={
                  saving || status.phase === 'samplingBaseline' || status.phase === 'capturingWindow'
                }
                className="flex items-center gap-1.5 rounded-lg bg-emerald-600 px-3.5 py-2 text-xs font-medium text-white hover:bg-emerald-700 disabled:opacity-40"
              >
                <Radio className="h-3.5 w-3.5" />
                开始录制
              </button>

              {status.result && (
                <button
                  onClick={() => handleStartRecord(true)}
                  disabled={
                    saving || status.phase === 'samplingBaseline' || status.phase === 'capturingWindow'
                  }
                  className="flex items-center gap-1.5 rounded-lg bg-white px-3 py-2 text-xs font-medium text-blue-700 ring-1 ring-blue-300 hover:bg-blue-50 disabled:opacity-40"
                >
                  <ShieldCheck className="h-3.5 w-3.5" />
                  再点一次验证稳定性
                </button>
              )}

              <button
                onClick={() => {
                  setConfirmedOverwrite(null);
                  api.snifferReset().then(setStatus).catch(() => {});
                }}
                disabled={saving}
                className="flex items-center gap-1 rounded-lg bg-slate-100 px-2.5 py-2 text-xs text-slate-600 hover:bg-slate-200"
              >
                <RotateCcw className="h-3.5 w-3.5" />
                重置
              </button>
            </div>

            {/* Live Raw Packet Stream */}
            {status.recentPackets.length > 0 && (
              <div className="space-y-1.5 rounded-xl border border-slate-200 bg-slate-50 p-3">
                <div className="flex items-center justify-between">
                  <span className="text-[11px] font-medium text-slate-700">
                    实时抓包记录（最近 {status.recentPackets.length} 条）
                  </span>
                  <span className="text-[10px] text-slate-500">
                    如自动过滤未命中，可直接点击右侧「选用」
                  </span>
                </div>
                <div className="max-h-36 space-y-1 overflow-y-auto pr-1">
                  {status.recentPackets.map((pkt) => (
                    <div
                      key={pkt.id}
                      className="flex items-center justify-between gap-2 rounded-md border border-slate-200/80 bg-white px-2 py-1 font-mono text-[10px]"
                    >
                      <div className="select-text min-w-0 truncate">
                        <span className="text-blue-700">{pkt.reportType}</span>{' '}
                        <span className="text-slate-500">id={pkt.reportId}</span>{' '}
                        <span className="text-slate-400">
                          {pkt.vendorId}:{pkt.productId}
                        </span>{' '}
                        <span className="text-emerald-700">{pkt.hex}</span>
                      </div>
                      <button
                        onClick={() => handleSelectRawPacket(pkt.id)}
                        disabled={saving}
                        className="shrink-0 rounded bg-blue-50 px-1.5 py-0.5 font-sans text-[10px] font-medium text-blue-700 ring-1 ring-blue-200 hover:bg-blue-100"
                      >
                        选用
                      </button>
                    </div>
                  ))}
                </div>
              </div>
            )}
          </div>

          {/* Step 3: Result, Verification & Save */}
          {status.result && (
            <div className="space-y-3 border-t border-slate-100 pt-4">
              <div className="text-xs font-semibold text-slate-700">3. 报文检查与保存</div>

              <div className="select-text grid grid-cols-2 gap-2 rounded-lg border border-slate-200 bg-slate-50 p-3 font-mono text-[11px] text-slate-700">
                <div>设备名：{status.result.productName}</div>
                <div>
                  VID/PID：{status.result.vendorId} / {status.result.productId}
                </div>
                <div>
                  UsagePage / Usage：{status.result.usagePage} / {status.result.usage}
                </div>
                <div>
                  捕获 {status.result.packets.length} 包（过滤 {status.result.filteredNoiseCount} 条背景包）
                </div>
              </div>

              {status.result.flashWearWarning && (
                <div className="flex items-start gap-2 rounded-lg border border-amber-200 bg-amber-50 p-3 text-xs text-amber-800">
                  <AlertTriangle className="mt-0.5 h-4 w-4 shrink-0" />
                  <div>
                    本次捕获到 {status.result.packets.length} 条报文（超过 5 条），可能涉及设备存储区写入，建议谨慎用于高频自动切换。
                  </div>
                </div>
              )}

              {status.verifyDiff && (
                <div
                  className={`flex items-start gap-2 rounded-lg border p-3 text-xs ${
                    status.verifyDiff.verdict === 'staticPerfect'
                      ? 'border-emerald-200 bg-emerald-50 text-emerald-800'
                      : 'border-rose-200 bg-rose-50 text-rose-800'
                  }`}
                >
                  {status.verifyDiff.verdict === 'staticPerfect' ? (
                    <CheckCircle2 className="mt-0.5 h-4 w-4 shrink-0" />
                  ) : (
                    <AlertTriangle className="mt-0.5 h-4 w-4 shrink-0" />
                  )}
                  <div className="space-y-1">
                    <div>{status.verifyDiff.message}</div>
                    {status.verifyDiff.diffs.length > 0 && (
                      <div className="select-text font-mono text-[11px] opacity-80">
                        变化字节偏移：
                        {status.verifyDiff.diffs
                          .map((d) => `#${d.packetIndex}:[${d.changedByteOffsets.join(',')}]`)
                          .join(' ')}
                      </div>
                    )}
                  </div>
                </div>
              )}

              <div className="select-text max-h-36 space-y-1 overflow-y-auto rounded-lg border border-slate-200 bg-slate-50 p-2.5 font-mono text-[11px]">
                {status.result.packets.map((pkt, idx) => (
                  <div key={idx} className="flex items-center justify-between gap-2">
                    <span className="truncate">
                      <span className="text-blue-700">{pkt.type}</span>{' '}
                      <span className="text-slate-500">id={pkt.reportId}</span>{' '}
                      <span className="text-emerald-700">{pkt.hex}</span>
                    </span>
                    <span className="shrink-0 text-slate-400">+{pkt.delayMs}ms</span>
                  </div>
                ))}
              </div>

              <div className="flex items-center justify-between rounded-lg border border-slate-200 bg-slate-50 px-3 py-2">
                <span className="text-xs text-slate-600">
                  测试发送前会自动关闭抓包窗口，避免网页占用设备连接
                </span>
                <button
                  onClick={handleSafeTestReplay}
                  disabled={testing}
                  className="flex items-center gap-1.5 rounded-lg bg-emerald-600 px-3 py-1.5 text-xs font-medium text-white hover:bg-emerald-700 disabled:opacity-40"
                >
                  <Play className="h-3 w-3" />
                  {testing ? '发送中...' : '测试发送'}
                </button>
              </div>

              <fieldset
                disabled={saving}
                className={`grid gap-2.5 pt-1 ${targetDeviceId ? 'grid-cols-3' : 'grid-cols-2'}`}
              >
                <div>
                  <label className="mb-1 block text-[11px] text-slate-600">保存到设备</label>
                  <select
                    value={targetDeviceId}
                    onChange={(e) => {
                      setManualDeviceId(e.target.value);
                      setConfirmedOverwrite(null);
                    }}
                    className="w-full rounded-lg border border-slate-300 bg-white px-2.5 py-1.5 text-xs text-slate-800 outline-none focus:border-blue-500"
                  >
                    <option value="">+ 创建为新设备</option>
                    {devices.map((d) => (
                      <option key={d.deviceId} value={d.deviceId}>
                        {d.name}
                      </option>
                    ))}
                  </select>
                </div>

                {!targetDeviceId && (
                  <div>
                    <label className="mb-1 block text-[11px] text-slate-600">设备名称</label>
                    <input
                      value={newDeviceName}
                      onChange={(e) => setNewDeviceNameInput(e.target.value)}
                      placeholder="例如：无线鼠标"
                      className="w-full rounded-lg border border-slate-300 bg-white px-2.5 py-1.5 text-xs text-slate-900 outline-none focus:border-blue-500"
                    />
                  </div>
                )}

                <div>
                  <label className="mb-1 block text-[11px] text-slate-600">连接方式标签</label>
                  <input
                    value={transportLabel}
                    onChange={(e) => setTransportLabel(e.target.value)}
                    placeholder="2.4g / wired"
                    className="w-full rounded-lg border border-slate-300 bg-white px-2.5 py-1.5 font-mono text-xs text-slate-900 outline-none focus:border-blue-500"
                  />
                </div>

                <div>
                  <label className="mb-1 block text-[11px] text-slate-600">动作名称</label>
                  <input
                    value={actionName}
                    onChange={(e) => {
                      setActionNameInput(e.target.value);
                      setConfirmedOverwrite(null);
                    }}
                    placeholder="例如：profile_1"
                    className="w-full rounded-lg border border-slate-300 bg-white px-2.5 py-1.5 font-mono text-xs text-slate-900 outline-none focus:border-blue-500"
                  />
                </div>
              </fieldset>
              {overwriteKey && (
                <label className="flex items-center gap-2 rounded-lg border border-amber-200 bg-amber-50 px-3 py-2 text-xs text-amber-800">
                  <input
                    type="checkbox"
                    disabled={saving}
                    checked={confirmedOverwrite === overwriteKey}
                    onChange={(e) => setConfirmedOverwrite(e.target.checked ? overwriteKey : null)}
                  />
                  确认覆盖设备「{targetDevice?.name}」上的动作「{cleanAction}」
                </label>
              )}
            </div>
          )}
        </div>

        <div className="flex justify-end gap-2 border-t border-slate-200 px-5 py-3">
          <button
            onClick={handleCloseModal}
            disabled={saving}
            className="rounded-lg px-3.5 py-2 text-xs text-slate-600 hover:bg-slate-100"
          >
            关闭
          </button>
          <button
            onClick={handleSaveAction}
            disabled={!result || saving || needsOverwriteConfirmation}
            className="rounded-lg bg-blue-600 px-4 py-2 text-xs font-medium text-white hover:bg-blue-700 disabled:opacity-40"
          >
            {saving ? '保存中...' : '保存动作'}
          </button>
        </div>
      </div>
    </div>
  );
};
