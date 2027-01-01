import { useState, useEffect, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { BayzipLogo } from "./BayzipLogo";
import { formatBytes } from "../utils/format";
import {
  getArchiveStemName,
  getParentDirectory,
  isUnsupportedEncryptedRarError,
  joinExtractSubfolder,
} from "../utils/archive";
import { ArchiveInfo, ExtractProgress, ExtractResult, StartupCommand } from "../types";
import { APP_VERSION } from "../version";

type MiniExtractState = "inspecting" | "password" | "extracting" | "done" | "error";

function isMiniExtractAction(action?: string | null): boolean {
  return (
    action === "extract-here" ||
    action === "extract-to-folder" ||
    action === "mini-extract"
  );
}

export function MiniExtractWindow() {
  const [state, setState] = useState<MiniExtractState>("inspecting");
  const [archiveQueue, setArchiveQueue] = useState<string[]>([]);
  const [queueIndex, setQueueIndex] = useState<number>(0);
  const [archivePath, setArchivePath] = useState<string>("");
  const [archiveFilename, setArchiveFilename] = useState<string>("");
  const [destination, setDestination] = useState<string>("");
  const [extractToSubfolder, setExtractToSubfolder] = useState<boolean>(true);
  const [expectedSize, setExpectedSize] = useState<number | undefined>(undefined);

  // Password Prompt State
  const [password, setPassword] = useState<string>("");
  const [showPassword, setShowPassword] = useState<boolean>(false);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);
  const inputRef = useRef<HTMLInputElement | null>(null);

  // Live Extraction State
  const [percent, setPercent] = useState<number>(0);
  const [currentFile, setCurrentFile] = useState<string>("Initializing extraction...");
  const [bytesExtracted, setBytesExtracted] = useState<number>(0);
  const [totalBytes, setTotalBytes] = useState<number>(0);
  const [isCancelling, setIsCancelling] = useState<boolean>(false);
  const [speedText, setSpeedText] = useState<string>("");
  const [etaText, setEtaText] = useState<string>("");
  const [outputDirectory, setOutputDirectory] = useState<string>("");

  const historyRef = useRef<{ timestamp: number; bytes: number }[]>([]);
  const activeExtractPromiseRef = useRef<Promise<unknown> | null>(null);
  const autoExitTimerRef = useRef<number | null>(null);
  const isExitingRef = useRef<boolean>(false);
  const isCheckingCloseRef = useRef<boolean>(false);
  const allowCloseRef = useRef<boolean>(false);
  const isMountedRef = useRef<boolean>(true);
  const expectedSizeRef = useRef<number>(0);
  const archiveQueueRef = useRef<string[]>([]);
  const queueIndexRef = useRef<number>(0);
  const stateRef = useRef<MiniExtractState>("inspecting");
  stateRef.current = state;

  useEffect(() => {
    expectedSizeRef.current = expectedSize ?? 0;
  }, [expectedSize]);

  useEffect(() => {
    return () => {
      if (autoExitTimerRef.current !== null) {
        window.clearTimeout(autoExitTimerRef.current);
        autoExitTimerRef.current = null;
      }
    };
  }, []);

  // Calculate dynamic throughput
  useEffect(() => {
    if (state !== "extracting" || bytesExtracted <= 0) return;

    const now = Date.now();
    historyRef.current.push({ timestamp: now, bytes: bytesExtracted });

    const windowStart = now - 1500;
    historyRef.current = historyRef.current.filter((item) => item.timestamp >= windowStart);

    if (historyRef.current.length >= 2) {
      const oldest = historyRef.current[0];
      const deltaBytes = bytesExtracted - oldest.bytes;
      const deltaTimeSec = (now - oldest.timestamp) / 1000;

      if (deltaTimeSec > 0.1 && deltaBytes >= 0) {
        const bytesPerSec = deltaBytes / deltaTimeSec;
        setSpeedText(`${formatBytes(bytesPerSec)}/s`);

        if (totalBytes > 0 && bytesPerSec > 1024) {
          const remainingBytes = Math.max(0, totalBytes - bytesExtracted);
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
  }, [bytesExtracted, totalBytes, state]);

  // Close guard so Alt+F4 mid-extraction cancels cleanly and honors begin_window_close
  const handleCancelRef = useRef<() => Promise<void>>(async () => {});
  const handleExitRef = useRef<() => Promise<void>>(async () => {});
  useEffect(() => {
    let isMounted = true;
    let unlistenClose: (() => void) | undefined;

    getCurrentWindow()
      .onCloseRequested(async (event) => {
        if (allowCloseRef.current) return;
        event.preventDefault();
        if (stateRef.current === "extracting") {
          await handleCancelRef.current();
        } else {
          await handleExitRef.current();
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

  const inspectAndBeginTarget = async (
    target: string,
    idx: number,
    queue: string[],
    shouldSubfolder: boolean
  ) => {
    setState("inspecting");
    setArchivePath(target);
    const fname = target.split(/[/\\]/).pop() || "archive";
    setArchiveFilename(fname);
    queueIndexRef.current = idx;
    setQueueIndex(idx);

    const parent = getParentDirectory(target);
    setDestination(parent);
    setPassword("");
    setErrorMessage(null);
    setPercent(0);
    setBytesExtracted(0);
    setTotalBytes(0);
    historyRef.current = [];
    setSpeedText("");
    setEtaText("");

    try {
      const info = await invoke<ArchiveInfo>("get_archive_info", { path: target });
      setExpectedSize(info.total_uncompressed_size || info.size || undefined);

      if (info.is_encrypted) {
        setState("password");
      } else {
        await startExtraction(
          target,
          parent,
          shouldSubfolder,
          undefined,
          info.total_uncompressed_size || info.size,
          idx,
          queue
        );
      }
    } catch (inspectErr) {
      const errStr = String(inspectErr);
      if (isUnsupportedEncryptedRarError(errStr)) {
        setErrorMessage(errStr);
        setState("error");
      } else if (
        errStr.toLowerCase().includes("password") ||
        errStr.toLowerCase().includes("encrypt") ||
        errStr.toLowerCase().includes("decrypt")
      ) {
        setState("password");
      } else {
        await startExtraction(target, parent, shouldSubfolder, undefined, undefined, idx, queue);
      }
    }
  };

  const didInitRef = useRef(false);

  // Setup progress & single-instance listeners, then initialize strictly from consume_pending_commands
  useEffect(() => {
    isMountedRef.current = true;
    let isMounted = true;
    let unlistenProgress: (() => void) | undefined;
    let unlistenSingleInstance: (() => void) | undefined;

    const applyIncomingCommands = (commands: StartupCommand[]) => {
      const validCommands = commands.filter(
        (cmd) => cmd && isMiniExtractAction(cmd.action) && cmd.paths?.length > 0
      );
      if (validCommands.length === 0) return false;

      const incoming = Array.from(
        new Set(
          validCommands.flatMap((c) => c.paths.map((p) => p.trim()).filter(Boolean))
        )
      );
      if (incoming.length === 0) return false;

      if (
        archiveQueueRef.current.length === 0 ||
        stateRef.current === "done" ||
        stateRef.current === "error"
      ) {
        if (autoExitTimerRef.current !== null) {
          window.clearTimeout(autoExitTimerRef.current);
          autoExitTimerRef.current = null;
        }
        const shouldSubfolder = validCommands[0].action !== "extract-here";
        archiveQueueRef.current = incoming;
        setArchiveQueue(incoming);
        setExtractToSubfolder(shouldSubfolder);
        inspectAndBeginTarget(incoming[0], 0, incoming, shouldSubfolder);
        return true;
      }

      const activeTail = archiveQueueRef.current.slice(queueIndexRef.current);
      const toAppend = incoming.filter((p) => !activeTail.includes(p));
      if (toAppend.length > 0) {
        const nextQueue = [...archiveQueueRef.current, ...toAppend];
        archiveQueueRef.current = nextQueue;
        setArchiveQueue(nextQueue);
      }
      return true;
    };

    const setupAndInit = async () => {
      const uProgress = await listen<ExtractProgress>("extract_progress", (event) => {
        if (!isMounted) return;
        setPercent(event.payload.percent);
        setCurrentFile(event.payload.current_file || "Extracting...");
        setBytesExtracted(event.payload.bytes_extracted);
        const reportedTotal = event.payload.total_bytes ?? 0;
        setTotalBytes(reportedTotal > 0 ? reportedTotal : expectedSizeRef.current);
      });
      if (!isMounted) {
        uProgress();
        return;
      }
      unlistenProgress = uProgress;

      const uSingleInstance = await listen<StartupCommand>("single_instance_command", (event) => {
        if (!isMounted || isExitingRef.current || !event.payload) return;
        applyIncomingCommands([event.payload]);
      });
      if (!isMounted) {
        uSingleInstance();
        return;
      }
      unlistenSingleInstance = uSingleInstance;

      if (didInitRef.current) return;
      didInitRef.current = true;

      try {
        const pending = await invoke<StartupCommand[]>("consume_pending_commands", {
          windowLabel: "mini-extract",
        });
        if (!isMounted) return;

        const applied = Array.isArray(pending) && applyIncomingCommands(pending);
        if (!applied) {
          setErrorMessage("Mini extract window launched without a valid extract action or archive path.");
          setState("error");
        }
      } catch (err) {
        if (!isMounted) return;
        setErrorMessage(String(err));
        setState("error");
      }
    };

    setupAndInit();

    return () => {
      isMounted = false;
      isMountedRef.current = false;
      if (unlistenProgress) unlistenProgress();
      if (unlistenSingleInstance) unlistenSingleInstance();
    };
  }, []);

  // Auto-focus input when in password mode
  useEffect(() => {
    if (state !== "password") return;
    const timer = window.setTimeout(() => {
      inputRef.current?.focus();
      inputRef.current?.select();
    }, 60);
    return () => window.clearTimeout(timer);
  }, [state]);

  // Main extraction routine
  const startExtraction = async (
    targetArchive: string,
    targetDest: string,
    subfolder: boolean,
    pwd?: string,
    size?: number,
    idx = queueIndex,
    queue = archiveQueue
  ) => {
    setState("extracting");
    setErrorMessage(null);
    setIsCancelling(false);
    setPercent(0);
    setCurrentFile("Preparing extraction...");
    setBytesExtracted(0);
    historyRef.current = [];
    setSpeedText("");
    setEtaText("");

    let finalDest = targetDest;
    if (subfolder) {
      const stem = getArchiveStemName(targetArchive.split(/[/\\]/).pop() || "archive");
      finalDest = joinExtractSubfolder(targetDest, stem);
    }

    try {
      const extractPromise = invoke<ExtractResult>("extract_archive", {
        archivePath: targetArchive,
        destination: finalDest,
        password: pwd && pwd.trim() ? pwd.trim() : undefined,
        expectedSize: size || expectedSize,
        extractToSubfolder: subfolder,
      });
      activeExtractPromiseRef.current = extractPromise;
      const res = await extractPromise;
      activeExtractPromiseRef.current = null;

      setOutputDirectory(res.output_directory);
      setPassword("");

      const liveQueue = archiveQueueRef.current.length > 0 ? archiveQueueRef.current : queue;
      if (idx + 1 < liveQueue.length) {
        await inspectAndBeginTarget(liveQueue[idx + 1], idx + 1, liveQueue, subfolder);
        return;
      }

      setState("done");

      // Reveal output folder in Windows Explorer
      if (res.output_directory) {
        revealItemInDir(res.output_directory).catch(() => {});
      }

      // Automatically close window after a smooth 1.1s confirmation
      if (autoExitTimerRef.current !== null) {
        window.clearTimeout(autoExitTimerRef.current);
      }
      autoExitTimerRef.current = window.setTimeout(() => {
        autoExitTimerRef.current = null;
        handleExit();
      }, 1100);
    } catch (err) {
      activeExtractPromiseRef.current = null;
      console.error("Mini extract error:", err);
      const errStr = String(err);
      if (/cancel+ed/i.test(errStr)) {
        handleExit();
      } else if (isUnsupportedEncryptedRarError(errStr)) {
        setErrorMessage(errStr);
        setState("error");
      } else if (
        errStr.toLowerCase().includes("password") ||
        errStr.toLowerCase().includes("encrypt") ||
        errStr.toLowerCase().includes("decrypt")
      ) {
        setErrorMessage("Incorrect password. Please try again.");
        setPassword("");
        setState("password");
      } else {
        setErrorMessage(errStr);
        setState("error");
      }
    }
  };

  const handlePasswordSubmit = () => {
    if (!password.trim() || state === "extracting") return;
    startExtraction(
      archivePath,
      destination,
      extractToSubfolder,
      password,
      expectedSize,
      queueIndex,
      archiveQueue
    );
  };

  const handleCancel = async () => {
    if (state === "extracting") {
      setIsCancelling(true);
      try {
        await invoke("cancel_extraction");
      } catch (e) {
        console.error("Cancel extraction error:", e);
      }
      const pending = activeExtractPromiseRef.current;
      if (pending) {
        await Promise.race([
          pending.catch(() => {}),
          new Promise((r) => setTimeout(r, 1500)),
        ]);
      } else {
        await new Promise((r) => setTimeout(r, 350));
      }
    }
    handleExit();
  };
  handleCancelRef.current = handleCancel;

  const handleExit = async () => {
    if (isExitingRef.current || isCheckingCloseRef.current) return;
    isCheckingCloseRef.current = true;
    if (autoExitTimerRef.current !== null) {
      window.clearTimeout(autoExitTimerRef.current);
      autoExitTimerRef.current = null;
    }

    const okToClose = await invoke<boolean>("begin_window_close", {
      windowLabel: "mini-extract",
    }).catch(() => true);

    if (!okToClose) {
      isCheckingCloseRef.current = false;
      const pending = await invoke<StartupCommand[]>("consume_pending_commands", {
        windowLabel: "mini-extract",
      }).catch(() => [] as StartupCommand[]);
      if (!isMountedRef.current) return;
      const valid = pending.filter(
        (cmd) => cmd && isMiniExtractAction(cmd.action) && cmd.paths?.length > 0
      );
      if (valid.length > 0) {
        const incoming = Array.from(
          new Set(valid.flatMap((c) => c.paths.map((p) => p.trim()).filter(Boolean)))
        );
        if (incoming.length > 0) {
          const shouldSubfolder = valid[0].action !== "extract-here";
          archiveQueueRef.current = incoming;
          setArchiveQueue(incoming);
          setExtractToSubfolder(shouldSubfolder);
          inspectAndBeginTarget(incoming[0], 0, incoming, shouldSubfolder);
          return;
        }
      }
      await invoke<boolean>("begin_window_close", {
        windowLabel: "mini-extract",
      }).catch(() => true);
      isCheckingCloseRef.current = true;
    }

    isCheckingCloseRef.current = false;
    isExitingRef.current = true;
    allowCloseRef.current = true;
    await getCurrentWindow().close().catch(() => {});
  };
  handleExitRef.current = handleExit;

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
        {/* Left Branding */}
        <div data-tauri-drag-region className="flex items-center space-x-2 px-3 h-full cursor-default">
          <div data-tauri-drag-region className="w-3.5 h-3.5 flex items-center justify-center pointer-events-none">
            <BayzipLogo className="w-3.5 h-3.5 rounded-sm pointer-events-none" />
          </div>
          <span data-tauri-drag-region className="text-xs font-semibold text-[#F4F4F6] tracking-wide pointer-events-none">
            Bayzip Extract
          </span>
          <span data-tauri-drag-region className="text-[9px] font-mono text-[#888888] bg-[#202024] px-1.5 py-0.2 rounded border border-[#2E2E34] pointer-events-none">
            v{APP_VERSION}
          </span>
        </div>

        {/* Center Draggable Surface */}
        <div data-tauri-drag-region className="flex-1 h-full cursor-default" />

        {/* Controls */}
        <div className="flex items-center h-full pointer-events-auto">
          <button
            type="button"
            onClick={handleMinimize}
            className="h-full px-3 flex items-center justify-center text-[#9CA3AF] hover:bg-[#2A2A30] hover:text-white transition-colors cursor-pointer"
            title="Minimize"
          >
            <svg className="w-3.5 h-3.5" viewBox="0 0 12 12" fill="currentColor">
              <rect y="5" width="12" height="1.5" rx="0.5" />
            </svg>
          </button>
          <button
            type="button"
            onClick={handleCancel}
            className="h-full px-3 flex items-center justify-center text-[#9CA3AF] hover:bg-[#E81123] hover:text-white transition-colors cursor-pointer"
            title="Close"
          >
            <svg className="w-3.5 h-3.5" viewBox="0 0 12 12" fill="currentColor">
              <path d="M1.5 1.5l9 9m0-9l-9 9" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
            </svg>
          </button>
        </div>
      </div>

      {/* Main Body */}
      <div className="flex-1 p-5 flex flex-col justify-center">
        {/* STATE 1: INSPECTING */}
        {state === "inspecting" && (
          <div className="flex flex-col items-center justify-center space-y-3 py-4">
            <svg className="animate-spin h-6 w-6 text-[#38BDF8]" fill="none" viewBox="0 0 24 24">
              <circle className="opacity-25" cx="12" cy="12" r="10" stroke="currentColor" strokeWidth="4"></circle>
              <path className="opacity-75" fill="currentColor" d="M4 12a8 8 0 018-8V0C5.373 0 0 5.373 0 12h4zm2 5.291A7.962 7.962 0 014 12H0c0 3.042 1.135 5.824 3 7.938l3-2.647z"></path>
            </svg>
            <div className="text-xs text-[#9CA3AF]">Analyzing archive container...</div>
          </div>
        )}

        {/* STATE 2: PASSWORD PROMPT */}
        {state === "password" && (
          <div className="space-y-3">
            <div className="flex items-center space-x-2.5">
              <div className="w-8 h-8 rounded-lg bg-[#38BDF8]/15 border border-[#38BDF8]/30 flex items-center justify-center shrink-0">
                <svg className="w-4 h-4 text-[#38BDF8]" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                  <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M12 15v2m-6 4h12a2 2 0 002-2v-6a2 2 0 00-2-2H6a2 2 0 00-2 2v6a2 2 0 002 2zm10-10V7a4 4 0 00-8 0v4h8z" />
                </svg>
              </div>
              <div className="truncate">
                <div className="flex items-center space-x-2">
                  <h3 className="text-xs font-semibold text-white tracking-wide">Password Required</h3>
                  {archiveFilename && (
                    <span className="text-[10px] text-[#38BDF8] font-mono bg-[#161618] px-1.5 py-0.5 rounded border border-[#2E2E34] truncate max-w-[180px]">
                      {archiveFilename}
                      {archiveQueue.length > 1 ? ` (${queueIndex + 1}/${archiveQueue.length})` : ""}
                    </span>
                  )}
                </div>
                <p className="text-[11px] text-[#9CA3AF]">Enter password to unlock and extract this archive.</p>
              </div>
            </div>

            <div>
              <div className="relative">
                <input
                  ref={inputRef}
                  type={showPassword ? "text" : "password"}
                  value={password}
                  onChange={(e) => setPassword(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" && password.trim()) {
                      e.preventDefault();
                      handlePasswordSubmit();
                    } else if (e.key === "Escape") {
                      handleCancel();
                    }
                  }}
                  placeholder="Enter archive password..."
                  className="w-full bg-[#141416] text-white text-xs pl-3 pr-10 py-2.5 rounded-lg border border-[#383842] focus:border-[#38BDF8] outline-none font-mono placeholder-[#666] transition-colors"
                />
                <button
                  type="button"
                  onClick={() => setShowPassword(!showPassword)}
                  className="absolute inset-y-0 right-0 pr-3 flex items-center text-[#888] hover:text-white cursor-pointer"
                  title={showPassword ? "Hide password" : "Show password"}
                >
                  {showPassword ? (
                    <svg className="w-4 h-4" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                      <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M13.875 18.825A10.05 10.05 0 0112 19c-4.478 0-8.268-2.943-9.543-7a9.97 9.97 0 011.563-3.029m5.858.908a3 3 0 114.243 4.243M9.878 9.878l4.242 4.242M9.88 9.88l-3.29-3.29m7.532 7.532l3.29 3.29M3 3l18 18" />
                    </svg>
                  ) : (
                    <svg className="w-4 h-4" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                      <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M15 12a3 3 0 11-6 0 3 3 0 016 0z" />
                      <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M2.458 12C3.732 7.943 7.523 5 12 5c4.478 0 8.268 2.943 9.542 7-1.274 4.057-5.064 7-9.542 7-4.477 0-8.268-2.943-9.542-7z" />
                    </svg>
                  )}
                </button>
              </div>
            </div>

            {errorMessage && (
              <div className="text-[11px] text-rose-400 bg-rose-950/40 px-2.5 py-1.5 rounded-lg border border-rose-900/50 flex items-center space-x-1.5">
                <svg className="w-3.5 h-3.5 text-rose-400 shrink-0" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                  <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M12 9v2m0 4h.01m-6.938 4h13.856c1.54 0 2.502-1.667 1.732-3L13.732 4c-.77-1.333-2.694-1.333-3.464 0L3.34 16c-.77 1.333.192 3 1.732 3z" />
                </svg>
                <span className="truncate">{errorMessage}</span>
              </div>
            )}

            <div className="flex justify-end space-x-2 pt-1">
              <button
                type="button"
                onClick={handleCancel}
                className="px-3.5 py-1.5 bg-[#2A2A30] hover:bg-[#34343C] text-[#D1D5DB] text-xs font-medium rounded-lg border border-[#383842] transition-colors cursor-pointer"
              >
                Cancel
              </button>
              <button
                type="button"
                disabled={!password.trim()}
                onClick={handlePasswordSubmit}
                className="px-4 py-1.5 bg-[#38BDF8] hover:bg-[#0284C7] disabled:opacity-50 disabled:cursor-not-allowed text-black text-xs font-semibold rounded-lg transition-colors cursor-pointer flex items-center space-x-1.5 shadow-md shadow-sky-500/10"
              >
                <span>Decrypt & Extract</span>
              </button>
            </div>
          </div>
        )}

        {/* STATE 3: EXTRACTING LIVE HUD */}
        {state === "extracting" && (
          <div className="space-y-3.5">
            {/* Header: Title & Percentage */}
            <div className="flex items-center justify-between">
              <div className="flex items-center space-x-2 truncate mr-2">
                <span className="w-2 h-2 rounded-full bg-[#38BDF8] animate-pulse shrink-0"></span>
                <span className="font-semibold text-xs text-white tracking-wide truncate">
                  Extracting <span className="text-[#38BDF8]">{archiveFilename}</span>
                  {archiveQueue.length > 1 && (
                    <span className="ml-1.5 text-[10px] font-mono text-[#9CA3AF]">
                      ({queueIndex + 1}/{archiveQueue.length})
                    </span>
                  )}
                </span>
              </div>
              <div className="text-xs font-bold font-mono text-[#38BDF8] shrink-0">
                {Math.round(percent)}%
              </div>
            </div>

            {/* Glowing Smooth Progress Bar */}
            <div className="w-full bg-[#242428] rounded-full h-2 overflow-hidden border border-[#383842]/60 p-0.5">
              <div
                className="bg-gradient-to-r from-[#0284C7] to-[#38BDF8] h-full rounded-full transition-all duration-150 ease-out shadow-[0_0_12px_rgba(56,189,248,0.5)]"
                style={{ width: `${Math.min(100, Math.max(0, percent))}%` }}
              />
            </div>

            {/* Telemetry Stats Grid */}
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
                <span>Bytes: <span className="text-white font-mono">{formatBytes(bytesExtracted)}</span></span>
              </div>
            </div>

            {/* Action Footer */}
            <div className="flex justify-end pt-0.5">
              <button
                type="button"
                disabled={isCancelling}
                onClick={handleCancel}
                className="px-3.5 py-1.5 bg-[#2A2A30] hover:bg-[#34343C] text-[#D1D5DB] text-xs font-medium rounded-lg border border-[#383842] transition-colors cursor-pointer flex items-center space-x-1.5"
              >
                {isCancelling ? (
                  <>
                    <svg className="animate-spin h-3.5 w-3.5 text-[#38BDF8]" fill="none" viewBox="0 0 24 24">
                      <circle className="opacity-25" cx="12" cy="12" r="10" stroke="currentColor" strokeWidth="4"></circle>
                      <path className="opacity-75" fill="currentColor" d="M4 12a8 8 0 018-8V0C5.373 0 0 5.373 0 12h4zm2 5.291A7.962 7.962 0 014 12H0c0 3.042 1.135 5.824 3 7.938l3-2.647z"></path>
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

        {/* STATE 4: DONE */}
        {state === "done" && (
          <div className="flex flex-col items-center justify-center space-y-2.5 py-2">
            <div className="w-10 h-10 rounded-full bg-emerald-500/15 border border-emerald-500/30 flex items-center justify-center text-emerald-400">
              <svg className="w-5 h-5" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2.5} d="M5 13l4 4L19 7" />
              </svg>
            </div>
            <div className="text-center">
              <h3 className="text-xs font-semibold text-white">Extraction Complete</h3>
              <p className="text-[11px] text-[#9CA3AF] truncate max-w-sm mt-0.5" title={outputDirectory}>
                {outputDirectory || destination}
              </p>
            </div>
            <div className="text-[10px] text-emerald-400/80 animate-pulse">
              Opening folder in Explorer...
            </div>
          </div>
        )}

        {/* STATE 5: FATAL ERROR */}
        {state === "error" && (
          <div className="space-y-3 py-1">
            <div className="flex items-center space-x-2.5 text-rose-400">
              <svg className="w-5 h-5 shrink-0" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M12 9v2m0 4h.01m-6.938 4h13.856c1.54 0 2.502-1.667 1.732-3L13.732 4c-.77-1.333-2.694-1.333-3.464 0L3.34 16c-.77 1.333.192 3 1.732 3z" />
              </svg>
              <h3 className="text-xs font-semibold text-white">Extraction Failed</h3>
            </div>
            <div className="text-xs text-rose-300 bg-rose-950/40 p-2.5 rounded-lg border border-rose-900/50 break-all max-h-24 overflow-y-auto">
              {errorMessage || "An unexpected error occurred during extraction."}
            </div>
            <div className="flex justify-end">
              <button
                type="button"
                onClick={handleExit}
                className="px-4 py-1.5 bg-[#2A2A30] hover:bg-[#34343C] text-white text-xs font-medium rounded-lg border border-[#383842] transition-colors cursor-pointer"
              >
                Close
              </button>
            </div>
          </div>
        )}
      </div>
    </div>
  );
}
