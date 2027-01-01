import { useState, useEffect, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { BayzipLogo } from "./BayzipLogo";
import { formatBytes } from "../utils/format";
import { CompressProgress, CompressResult, StartupCommand } from "../types";
import { APP_VERSION } from "../version";

type QuickCompressState = "preparing" | "compressing" | "done" | "error";

interface QueuedBatch {
  format: string;
  paths: string[];
}

const BURST_COALESCE_MS = 150;
const AUTO_CLOSE_DELAY_MS = 1100;

function normalizeFormatLabel(fmt?: string | null): string {
  const clean = (fmt || ".bay").trim();
  if (!clean) return ".bay";
  return clean.startsWith(".") ? clean : `.${clean}`;
}

export function QuickCompressWindow() {
  const [state, setState] = useState<QuickCompressState>("preparing");
  const [targetFormat, setTargetFormat] = useState<string>(".bay");
  const [targetSummary, setTargetSummary] = useState<string>("items");
  const [percent, setPercent] = useState<number>(0);
  const [currentFile, setCurrentFile] = useState<string>("Preparing files...");
  const [bytesProcessed, setBytesProcessed] = useState<number>(0);
  const [totalBytes, setTotalBytes] = useState<number>(0);
  const [isCancelling, setIsCancelling] = useState<boolean>(false);
  const [speedText, setSpeedText] = useState<string>("");
  const [etaText, setEtaText] = useState<string>("");
  const [outputPath, setOutputPath] = useState<string>("");
  const [errorMessage, setErrorMessage] = useState<string | null>(null);

  const historyRef = useRef<{ timestamp: number; bytes: number }[]>([]);
  const activeCompressPromiseRef = useRef<Promise<unknown> | null>(null);
  const pendingBatchRef = useRef<QueuedBatch | null>(null);
  const queuedBatchesRef = useRef<QueuedBatch[]>([]);
  const burstTimerRef = useRef<number | null>(null);
  const autoCloseTimerRef = useRef<number | null>(null);
  const isRunningRef = useRef<boolean>(false);
  const isCancellingRef = useRef<boolean>(false);
  const isClosingRef = useRef<boolean>(false);
  const isCheckingCloseRef = useRef<boolean>(false);
  const allowCloseRef = useRef<boolean>(false);
  const didInitRef = useRef<boolean>(false);
  const isMountedRef = useRef<boolean>(true);

  const clearTimers = () => {
    if (burstTimerRef.current !== null) {
      window.clearTimeout(burstTimerRef.current);
      burstTimerRef.current = null;
    }
    if (autoCloseTimerRef.current !== null) {
      window.clearTimeout(autoCloseTimerRef.current);
      autoCloseTimerRef.current = null;
    }
  };

  const handleCloseWindow = async () => {
    if (isClosingRef.current || isCheckingCloseRef.current) return;
    isCheckingCloseRef.current = true;
    clearTimers();

    const okToClose = await invoke<boolean>("begin_window_close", {
      windowLabel: "quick-compress",
    }).catch(() => true);

    if (!okToClose) {
      isCheckingCloseRef.current = false;
      isCancellingRef.current = false;
      const pending = await invoke<StartupCommand[]>("consume_pending_commands", {
        windowLabel: "quick-compress",
      }).catch(() => [] as StartupCommand[]);
      if (!isMountedRef.current) return;
      const validPending = pending.filter((cmd) => cmd && cmd.paths?.length > 0);
      if (validPending.length > 0) {
        setState("preparing");
        for (const cmd of validPending) {
          enqueueCommand(cmd);
        }
        return;
      }
      await invoke<boolean>("begin_window_close", {
        windowLabel: "quick-compress",
      }).catch(() => true);
      isCheckingCloseRef.current = true;
    }

    isCheckingCloseRef.current = false;
    isClosingRef.current = true;
    allowCloseRef.current = true;
    await getCurrentWindow()
      .close()
      .catch(() => {});
  };

  const runBatch = async (format: string, paths: string[]) => {
    if (!isMountedRef.current || isClosingRef.current) return;

    const uniquePaths = Array.from(new Set(paths.map((p) => p.trim()).filter(Boolean)));
    if (uniquePaths.length === 0) {
      setErrorMessage("No valid target paths provided for quick compression.");
      setState("error");
      return;
    }

    const fmtLabel = normalizeFormatLabel(format);
    const firstLeaf = uniquePaths[0].split(/[/\\]/).filter(Boolean).pop() || uniquePaths[0];
    const summary =
      uniquePaths.length === 1 ? firstLeaf : `${uniquePaths.length} items`;

    isRunningRef.current = true;
    isCancellingRef.current = false;
    setTargetFormat(fmtLabel);
    setTargetSummary(summary);
    setState("compressing");
    setErrorMessage(null);
    setIsCancelling(false);
    setPercent(0);
    setCurrentFile("Preparing files...");
    setBytesProcessed(0);
    setTotalBytes(0);
    setSpeedText("");
    setEtaText("");
    historyRef.current = [];

    try {
      const compressPromise = invoke<CompressResult>("quick_compress_targets", {
        format: fmtLabel,
        paths: uniquePaths,
      });
      activeCompressPromiseRef.current = compressPromise;
      const res = await compressPromise;
      activeCompressPromiseRef.current = null;
      isRunningRef.current = false;

      if (!isMountedRef.current) return;

      if (!res.success) {
        const errMsg = res.error || "Quick compression failed.";
        if (/cancel+ed/i.test(errMsg) || isCancellingRef.current) {
          await handleCloseWindow();
          return;
        }
        setErrorMessage(errMsg);
        setState("error");
        return;
      }

      if (queuedBatchesRef.current.length > 0 && !isCancellingRef.current) {
        const nextBatch = queuedBatchesRef.current.shift()!;
        await runBatch(nextBatch.format, nextBatch.paths);
        return;
      }

      setOutputPath(res.output_path);
      setPercent(100);
      setState("done");

      if (res.output_path) {
        revealItemInDir(res.output_path).catch(() => {});
      }

      if (autoCloseTimerRef.current !== null) {
        window.clearTimeout(autoCloseTimerRef.current);
      }
      autoCloseTimerRef.current = window.setTimeout(() => {
        autoCloseTimerRef.current = null;
        handleCloseWindow();
      }, AUTO_CLOSE_DELAY_MS);
    } catch (err) {
      activeCompressPromiseRef.current = null;
      isRunningRef.current = false;
      if (!isMountedRef.current) return;
      const errStr = String(err);
      if (/cancel+ed/i.test(errStr) || isCancellingRef.current) {
        await handleCloseWindow();
      } else {
        setErrorMessage(errStr);
        setState("error");
      }
    }
  };

  const enqueueCommand = (cmd: StartupCommand) => {
    if (!cmd || !cmd.paths || cmd.paths.length === 0) return;
    if (isClosingRef.current || isCancellingRef.current) return;

    const fmt = normalizeFormatLabel(cmd.format);
    const incomingPaths = cmd.paths.map((p) => p.trim()).filter(Boolean);
    if (incomingPaths.length === 0) return;

    if (autoCloseTimerRef.current !== null) {
      window.clearTimeout(autoCloseTimerRef.current);
      autoCloseTimerRef.current = null;
    }

    if (isRunningRef.current) {
      const queue = queuedBatchesRef.current;
      const last = queue[queue.length - 1];
      if (last && last.format.toLowerCase() === fmt.toLowerCase()) {
        last.paths = Array.from(new Set([...last.paths, ...incomingPaths]));
      } else {
        queue.push({ format: fmt, paths: Array.from(new Set(incomingPaths)) });
      }
      return;
    }

    const current = pendingBatchRef.current;
    if (current && current.format.toLowerCase() === fmt.toLowerCase()) {
      current.paths = Array.from(new Set([...current.paths, ...incomingPaths]));
    } else if (current) {
      queuedBatchesRef.current.push({
        format: fmt,
        paths: Array.from(new Set(incomingPaths)),
      });
    } else {
      pendingBatchRef.current = {
        format: fmt,
        paths: Array.from(new Set(incomingPaths)),
      };
    }

    const activePending = pendingBatchRef.current;
    if (activePending) {
      setTargetFormat(activePending.format);
      const firstLeaf =
        activePending.paths[0].split(/[/\\]/).filter(Boolean).pop() ||
        activePending.paths[0];
      setTargetSummary(
        activePending.paths.length === 1
          ? firstLeaf
          : `${activePending.paths.length} items`
      );
    }

    if (burstTimerRef.current !== null) {
      window.clearTimeout(burstTimerRef.current);
    }
    burstTimerRef.current = window.setTimeout(() => {
      burstTimerRef.current = null;
      const batch = pendingBatchRef.current;
      pendingBatchRef.current = null;
      if (batch) {
        runBatch(batch.format, batch.paths);
      }
    }, BURST_COALESCE_MS);
  };

  // Calculate dynamic throughput
  useEffect(() => {
    if (state !== "compressing" || bytesProcessed <= 0) return;

    const now = Date.now();
    historyRef.current.push({ timestamp: now, bytes: bytesProcessed });

    const windowStart = now - 1500;
    historyRef.current = historyRef.current.filter((item) => item.timestamp >= windowStart);

    if (historyRef.current.length >= 2) {
      const oldest = historyRef.current[0];
      const deltaBytes = bytesProcessed - oldest.bytes;
      const deltaTimeSec = (now - oldest.timestamp) / 1000;

      if (deltaTimeSec > 0.1 && deltaBytes >= 0) {
        const bytesPerSec = deltaBytes / deltaTimeSec;
        setSpeedText(`${formatBytes(bytesPerSec)}/s`);

        if (totalBytes > 0 && bytesPerSec > 1024) {
          const remainingBytes = Math.max(0, totalBytes - bytesProcessed);
          if (remainingBytes > 0) {
            const remainingSec = Math.round(remainingBytes / bytesPerSec);
            if (remainingSec < 60) {
              setEtaText(`${remainingSec}s`);
            } else if (remainingSec < 3600) {
              const m = Math.floor(remainingSec / 60);
              const s = remainingSec % 60;
              setEtaText(`${m}m ${s}s`);
            } else {
              const h = Math.floor(remainingSec / 3600);
              const m = Math.floor((remainingSec % 3600) / 60);
              setEtaText(`${h}h ${m}m`);
            }
          } else {
            setEtaText("Finishing...");
          }
        } else {
          setEtaText("--:--");
        }
      }
    }
  }, [bytesProcessed, totalBytes, state]);

  // Register window close guard (cancels active compression and honors begin_window_close handshake)
  const handleCancelRef = useRef<() => Promise<void>>(async () => {});
  const handleCloseWindowRef = useRef<() => Promise<void>>(async () => {});
  handleCloseWindowRef.current = handleCloseWindow;
  useEffect(() => {
    let isMounted = true;
    let unlistenClose: (() => void) | undefined;

    getCurrentWindow()
      .onCloseRequested(async (event) => {
        if (allowCloseRef.current) return;
        event.preventDefault();
        if (isRunningRef.current || burstTimerRef.current !== null) {
          await handleCancelRef.current();
        } else {
          await handleCloseWindowRef.current();
        }
      })
      .then((fn) => {
        if (isMounted) {
          unlistenClose = fn;
        } else {
          fn();
        }
      })
      .catch(() => {});

    return () => {
      isMounted = false;
      if (unlistenClose) unlistenClose();
    };
  }, []);

  // Setup listeners BEFORE reading pending commands or invoking quick_compress_targets
  useEffect(() => {
    isMountedRef.current = true;
    let isEffectMounted = true;
    let unlistenProgress: (() => void) | undefined;
    let unlistenSingleInstance: (() => void) | undefined;

    const bootstrap = async () => {
      const uProgress = await listen<CompressProgress>("compress_progress", (event) => {
        if (!isEffectMounted) return;
        setPercent(event.payload.percent);
        setCurrentFile(event.payload.current_file || "Compressing...");
        setBytesProcessed(event.payload.bytes_processed);
        setTotalBytes(event.payload.total_bytes);
      });
      if (!isEffectMounted) {
        uProgress();
        return;
      }
      unlistenProgress = uProgress;

      const uSingleInstance = await listen<StartupCommand>("single_instance_command", (event) => {
        if (!isEffectMounted || isClosingRef.current || !event.payload) return;
        if (event.payload.action === "quick-compress") {
          enqueueCommand(event.payload);
        }
      });
      if (!isEffectMounted) {
        uSingleInstance();
        return;
      }
      unlistenSingleInstance = uSingleInstance;

      if (didInitRef.current) return;
      didInitRef.current = true;

      try {
        const pending = await invoke<StartupCommand[]>("consume_pending_commands", {
          windowLabel: "quick-compress",
        });
        if (!isEffectMounted) return;

        const initialCommands = Array.isArray(pending)
          ? pending.filter((cmd) => cmd && cmd.paths?.length > 0)
          : [];

        if (initialCommands.length === 0) {
          setErrorMessage("Quick compress window launched without target paths.");
          setState("error");
          return;
        }

        for (const cmd of initialCommands) {
          enqueueCommand(cmd);
        }
      } catch (err) {
        if (!isEffectMounted) return;
        setErrorMessage(String(err));
        setState("error");
      }
    };

    bootstrap();

    return () => {
      isEffectMounted = false;
      isMountedRef.current = false;
      clearTimers();
      if (unlistenProgress) unlistenProgress();
      if (unlistenSingleInstance) unlistenSingleInstance();
    };
  }, []);

  const handleCancel = async () => {
    if (isClosingRef.current) return;
    isCancellingRef.current = true;
    queuedBatchesRef.current = [];
    pendingBatchRef.current = null;
    clearTimers();

    if (isRunningRef.current) {
      setIsCancelling(true);
      try {
        await invoke("cancel_compression");
      } catch (e) {
        console.error("Cancel quick compression error:", e);
      }
      const pending = activeCompressPromiseRef.current;
      if (pending) {
        await Promise.race([
          pending.catch(() => {}),
          new Promise((r) => setTimeout(r, 1500)),
        ]);
      } else {
        await new Promise((r) => setTimeout(r, 350));
      }
    }
    await handleCloseWindow();
  };
  handleCancelRef.current = handleCancel;

  const handleMinimize = async () => {
    try {
      await getCurrentWindow().minimize();
    } catch (e) {
      console.error("Minimize error:", e);
    }
  };

  return (
    <div className="h-screen w-screen bg-[#18181A] text-white flex flex-col font-sans select-none overflow-hidden border border-[#383842] rounded-xl shadow-2xl">
      {/* Titlebar Header */}
      <div className="h-8 w-full flex justify-between items-center bg-[#141416] border-b border-[#2E2E34] cursor-default select-none shrink-0 relative z-50">
        <div data-tauri-drag-region className="flex items-center space-x-2 px-3 h-full cursor-default">
          <div data-tauri-drag-region className="w-3.5 h-3.5 flex items-center justify-center pointer-events-none">
            <BayzipLogo className="w-3.5 h-3.5 rounded-sm pointer-events-none" />
          </div>
          <span data-tauri-drag-region className="text-xs font-semibold text-[#F4F4F6] tracking-wide pointer-events-none">
            Bayzip Quick Compress
          </span>
          <span data-tauri-drag-region className="text-[9px] font-mono text-[#888888] bg-[#202024] px-1.5 py-0.2 rounded border border-[#2E2E34] pointer-events-none">
            v{APP_VERSION}
          </span>
        </div>

        <div data-tauri-drag-region className="flex-1 h-full cursor-default" />

        <div className="flex items-center h-full pointer-events-auto">
          <button
            type="button"
            onClick={handleMinimize}
            className="h-full px-3 flex items-center justify-center text-[#9CA3AF] hover:bg-[#2A2A30] hover:text-white transition-colors cursor-pointer"
            title="Minimize"
            aria-label="Minimize window"
          >
            <svg aria-hidden="true" className="w-3.5 h-3.5" viewBox="0 0 12 12" fill="currentColor">
              <rect y="5" width="12" height="1.5" rx="0.5" />
            </svg>
          </button>
          <button
            type="button"
            onClick={handleCancel}
            className="h-full px-3 flex items-center justify-center text-[#9CA3AF] hover:bg-[#E81123] hover:text-white transition-colors cursor-pointer"
            title="Close"
            aria-label="Close window"
          >
            <svg aria-hidden="true" className="w-3.5 h-3.5" viewBox="0 0 12 12" fill="currentColor">
              <path d="M1.5 1.5l9 9m0-9l-9 9" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
            </svg>
          </button>
        </div>
      </div>

      {/* Main Body */}
      <main className="flex-1 p-5 flex flex-col justify-center">
        {/* STATE 1: PREPARING */}
        {state === "preparing" && (
          <div className="flex flex-col items-center justify-center space-y-3 py-4" role="status" aria-live="polite">
            <svg aria-hidden="true" className="animate-spin h-6 w-6 text-[#38BDF8]" fill="none" viewBox="0 0 24 24">
              <circle className="opacity-25" cx="12" cy="12" r="10" stroke="currentColor" strokeWidth="4" />
              <path className="opacity-75" fill="currentColor" d="M4 12a8 8 0 018-8V0C5.373 0 0 5.373 0 12h4zm2 5.291A7.962 7.962 0 014 12H0c0 3.042 1.135 5.824 3 7.938l3-2.647z" />
            </svg>
            <div className="text-xs text-[#9CA3AF]">
              Preparing <span className="text-white font-medium">{targetSummary}</span> ({targetFormat})...
            </div>
          </div>
        )}

        {/* STATE 2: COMPRESSING LIVE HUD */}
        {state === "compressing" && (
          <div className="space-y-3.5">
            <div className="flex items-center justify-between">
              <div className="flex items-center space-x-2 truncate mr-2">
                <span className="w-2 h-2 rounded-full bg-[#38BDF8] animate-pulse shrink-0" />
                <span className="font-semibold text-xs text-white tracking-wide truncate">
                  Compressing <span className="text-[#38BDF8]">{targetSummary}</span>
                  <span className="ml-1.5 text-[10px] font-mono text-[#9CA3AF]">({targetFormat})</span>
                </span>
              </div>
              <div className="text-xs font-bold font-mono text-[#38BDF8] shrink-0">
                {Math.round(percent)}%
              </div>
            </div>

            <div
              role="progressbar"
              aria-label="Quick compression progress"
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={Math.round(percent)}
              className="w-full bg-[#242428] rounded-full h-2 overflow-hidden border border-[#383842]/60 p-0.5"
            >
              <div
                className="bg-gradient-to-r from-[#0284C7] to-[#38BDF8] h-full rounded-full transition-all duration-150 ease-out shadow-[0_0_12px_rgba(56,189,248,0.5)]"
                style={{ width: `${Math.min(100, Math.max(0, percent))}%` }}
              />
            </div>

            <div className="bg-[#141416] p-2.5 rounded-lg border border-[#2E2E34] space-y-1 text-[11px]">
              <div className="flex justify-between items-center text-[#9CA3AF]">
                <span className="truncate pr-2">File:</span>
                <span className="font-mono text-white truncate max-w-[280px]" title={currentFile}>
                  {currentFile}
                </span>
              </div>
              <div className="flex justify-between items-center text-[#9CA3AF]">
                <span>Speed: <span className="text-white font-mono">{speedText || "Streaming..."}</span></span>
                <span>ETA: <span className="text-white font-mono">{etaText || "--:--"}</span></span>
                <span>
                  Bytes:{" "}
                  <span className="text-white font-mono">
                    {totalBytes > 0
                      ? `${formatBytes(bytesProcessed)} / ${formatBytes(totalBytes)}`
                      : formatBytes(bytesProcessed)}
                  </span>
                </span>
              </div>
            </div>

            <div className="flex justify-end pt-0.5">
              <button
                type="button"
                disabled={isCancelling}
                onClick={handleCancel}
                className="px-3.5 py-1.5 bg-[#2A2A30] hover:bg-[#34343C] text-[#D1D5DB] text-xs font-medium rounded-lg border border-[#383842] transition-colors cursor-pointer flex items-center space-x-1.5 disabled:opacity-70"
              >
                {isCancelling ? (
                  <>
                    <svg aria-hidden="true" className="animate-spin h-3.5 w-3.5 text-[#38BDF8]" fill="none" viewBox="0 0 24 24">
                      <circle className="opacity-25" cx="12" cy="12" r="10" stroke="currentColor" strokeWidth="4" />
                      <path className="opacity-75" fill="currentColor" d="M4 12a8 8 0 018-8V0C5.373 0 0 5.373 0 12h4zm2 5.291A7.962 7.962 0 014 12H0c0 3.042 1.135 5.824 3 7.938l3-2.647z" />
                    </svg>
                    <span>Cancelling...</span>
                  </>
                ) : (
                  <span>Cancel</span>
                )}
              </button>
            </div>
          </div>
        )}

        {/* STATE 3: DONE */}
        {state === "done" && (
          <div className="flex flex-col items-center justify-center space-y-2.5 py-2" role="status" aria-live="polite">
            <div className="w-10 h-10 rounded-full bg-emerald-500/15 border border-emerald-500/30 flex items-center justify-center text-emerald-400">
              <svg aria-hidden="true" className="w-5 h-5" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2.5} d="M5 13l4 4L19 7" />
              </svg>
            </div>
            <div className="text-center">
              <h1 className="text-xs font-semibold text-white">Compression Complete</h1>
              <p className="text-[11px] text-[#9CA3AF] truncate max-w-sm mt-0.5" title={outputPath}>
                {outputPath}
              </p>
            </div>
            <div className="text-[10px] text-emerald-400/80 animate-pulse">
              Revealing archive in Explorer...
            </div>
          </div>
        )}

        {/* STATE 4: ERROR */}
        {state === "error" && (
          <div className="space-y-3 py-1" role="alert">
            <div className="flex items-center space-x-2.5 text-rose-400">
              <svg aria-hidden="true" className="w-5 h-5 shrink-0" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M12 9v2m0 4h.01m-6.938 4h13.856c1.54 0 2.502-1.667 1.732-3L13.732 4c-.77-1.333-2.694-1.333-3.464 0L3.34 16c-.77 1.333.192 3 1.732 3z" />
              </svg>
              <h1 className="text-xs font-semibold text-white">Compression Failed</h1>
            </div>
            <div className="text-xs text-rose-300 bg-rose-950/40 p-2.5 rounded-lg border border-rose-900/50 break-all max-h-24 overflow-y-auto">
              {errorMessage || "An unexpected error occurred during compression."}
            </div>
            <div className="flex justify-end">
              <button
                type="button"
                onClick={handleCloseWindow}
                className="px-4 py-1.5 bg-[#2A2A30] hover:bg-[#34343C] text-white text-xs font-medium rounded-lg border border-[#383842] transition-colors cursor-pointer"
              >
                Close
              </button>
            </div>
          </div>
        )}
      </main>
    </div>
  );
}
