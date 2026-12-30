import { formatBytes } from "../utils/format";
import { useState, useEffect, useMemo, useRef } from "react";
import { ArchiveEntryPreview } from "../types";
import { FileFormatIcon, getFileCategory } from "./FileFormatIcon";
import { useModalDismiss } from "../hooks/useModalDismiss";

function getLeafName(pathStr: string): string {
  return pathStr.split(/[/\\]/).pop() || pathStr;
}

interface FilePreviewModalProps {
  isOpen: boolean;
  onClose: () => void;
  preview: ArchiveEntryPreview | null;
  isLoading: boolean;
  error: string | null;
  archivePath: string;
}

// formatBytes imported from src/utils/format (V-CODE-01)

export function FilePreviewModal({
  isOpen,
  onClose,
  preview,
  isLoading,
  error,
  archivePath,
}: FilePreviewModalProps) {
  const [copied, setCopied] = useState(false);
  const [wrapText, setWrapText] = useState(true);
  const copyTimerRef = useRef<number | null>(null);

  const { handleBackdropClick } = useModalDismiss({ isOpen, onClose });

  // Clean up copied feedback timer on close/unmount
  useEffect(() => {
    if (!isOpen) {
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
        copyTimerRef.current = null;
      }
      setCopied(false);
    }
    return () => {
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
        copyTimerRef.current = null;
      }
    };
  }, [isOpen]);

  // Split and cap lines to prevent DOM lockup on large files (>3,000 lines)
  const { renderedLines, totalLineCount, isCapped } = useMemo(() => {
    if (!preview?.content || preview.preview_type === "image") {
      return { renderedLines: [], totalLineCount: 0, isCapped: false };
    }
    const allLines = preview.content.split("\n");
    const MAX_LINES = 3000;
    if (allLines.length > MAX_LINES) {
      return {
        renderedLines: allLines.slice(0, MAX_LINES),
        totalLineCount: allLines.length,
        isCapped: true,
      };
    }
    return {
      renderedLines: allLines,
      totalLineCount: allLines.length,
      isCapped: false,
    };
  }, [preview?.content, preview?.preview_type]);

  if (!isOpen) return null;

  const canShowTextControls = Boolean(preview?.content && preview.preview_type !== "image");

  const handleCopy = () => {
    if (preview?.content && preview.preview_type !== "image") {
      navigator.clipboard.writeText(preview.content).catch(() => {});
      setCopied(true);
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
      copyTimerRef.current = window.setTimeout(() => {
        copyTimerRef.current = null;
        setCopied(false);
      }, 2000);
    }
  };

  const getFileExtension = (name: string): string => {
    const leaf = getLeafName(name);
    const parts = leaf.split(".");
    return parts.length > 1 ? parts.pop()?.toUpperCase() || "FILE" : "FILE";
  };

  return (
    <div
      onClick={handleBackdropClick}
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/75 backdrop-blur-md p-4 animate-in fade-in duration-150"
    >
      <div
        role="dialog"
        aria-modal="true"
        onClick={(e) => e.stopPropagation()}
        className="bg-[#1E1E1E] border border-[#3E3E3E] rounded-xl shadow-2xl flex flex-col w-full max-w-4xl h-[80vh] overflow-hidden relative"
      >
        {/* Top Header Bar */}
        <div className="px-4 py-3 bg-[#262626] border-b border-[#3E3E3E] flex items-center justify-between shrink-0">
          <div className="flex items-center space-x-3 min-w-0 flex-1 mr-4">
            {/* File Format Icon */}
            <div className="w-8 h-8 rounded-lg bg-[#181818] border border-[#3A3A3A] flex items-center justify-center shrink-0">
              {preview?.is_restricted ? (
                <FileFormatIcon category="restricted" size="sm" />
              ) : (
                <FileFormatIcon fileName={preview?.name || ""} size="md" />
              )}
            </div>

            <div className="min-w-0">
              <div className="flex items-center space-x-2">
                <h3 className="text-sm font-semibold text-white truncate font-mono" title={preview?.name}>
                  {preview ? getLeafName(preview.name) : "File Preview"}
                </h3>
                {preview && (
                  <span className="text-[10px] font-mono uppercase bg-[#333333] text-[#A8A8A8] px-2 py-0.5 rounded border border-[#444444]">
                    {getFileExtension(preview.name)}
                  </span>
                )}
                {preview?.is_restricted && (
                  <span className="text-[10px] font-semibold bg-rose-500/20 text-rose-400 border border-rose-500/30 px-2 py-0.5 rounded-full flex items-center space-x-1">
                    <span>🛡️ Execution Blocked</span>
                  </span>
                )}
                {preview?.preview_type === "text" && !preview.is_restricted && (
                  <span className="text-[10px] font-medium bg-emerald-500/20 text-emerald-400 border border-emerald-500/30 px-2 py-0.5 rounded-full">
                    Safe In-Memory Preview
                  </span>
                )}
              </div>
              <p className="text-[11px] text-[#888888] truncate font-mono mt-0.5">
                {preview ? preview.name : archivePath}
              </p>
            </div>
          </div>

          {/* Action Buttons */}
          <div className="flex items-center space-x-2">
            {canShowTextControls && (
              <>
                <button
                  type="button"
                  onClick={() => setWrapText(!wrapText)}
                  className={`text-xs px-2.5 py-1 rounded border transition-colors cursor-pointer ${
                    wrapText
                      ? "bg-[#333333] text-[#60CDFF] border-[#444444]"
                      : "bg-[#2A2A2A] text-[#888888] border-[#3A3A3A] hover:text-white"
                  }`}
                  title="Toggle Word Wrap"
                >
                  Wrap
                </button>
                <button
                  type="button"
                  onClick={handleCopy}
                  className="text-xs px-2.5 py-1 bg-[#333333] hover:bg-[#3E3E3E] text-white rounded border border-[#444444] transition-colors flex items-center space-x-1 cursor-pointer"
                  title="Copy content to clipboard"
                >
                  {copied ? (
                    <>
                      <svg className="w-3.5 h-3.5 text-emerald-400" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                        <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M5 13l4 4L19 7" />
                      </svg>
                      <span className="text-emerald-400">Copied</span>
                    </>
                  ) : (
                    <>
                      <svg className="w-3.5 h-3.5 text-[#A8A8A8]" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                        <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M8 16H6a2 2 0 01-2-2V6a2 2 0 012-2h8a2 2 0 012 2v2m-6 12h8a2 2 0 002-2v-8a2 2 0 00-2-2h-8a2 2 0 00-2 2v8a2 2 0 002 2z" />
                      </svg>
                      <span>Copy</span>
                    </>
                  )}
                </button>
              </>
            )}

            <button
              type="button"
              onClick={onClose}
              className="text-[#888888] hover:text-white p-1.5 rounded hover:bg-[#333333] transition-colors cursor-pointer"
              title="Close Preview (Esc)"
            >
              <svg className="w-5 h-5" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M6 18L18 6M6 6l12 12" />
              </svg>
            </button>
          </div>
        </div>

        {/* Warning / Security Notice Banner */}
        {preview?.warning && (
          <div
            className={`px-4 py-2 border-b text-xs flex items-center space-x-2 ${
              preview.is_restricted
                ? "bg-rose-950/40 border-rose-800/40 text-rose-300"
                : "bg-amber-950/30 border-amber-800/30 text-amber-300"
            }`}
          >
            <svg className="w-4 h-4 shrink-0" fill="none" viewBox="0 0 24 24" stroke="currentColor">
              <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M12 9v2m0 4h.01m-6.938 4h13.856c1.54 0 2.502-1.667 1.732-3L13.732 4c-.77-1.333-2.694-1.333-3.464 0L3.34 16c-.77 1.333.192 3 1.732 3z" />
            </svg>
            <span className="flex-1">{preview.warning}</span>
          </div>
        )}

        {/* Preview Content Area */}
        <div className="flex-1 overflow-auto overscroll-contain bg-[#181818] relative custom-scrollbar">
          {isLoading ? (
            <div className="h-full flex flex-col items-center justify-center space-y-3 p-8 text-center">
              <div className="w-9 h-9 border-2 border-[#60CDFF] border-t-transparent rounded-full animate-spin" />
              <p className="text-sm font-medium text-white">Decompressing file from memory...</p>
              <p className="text-xs text-[#888888]">Zero bytes are being written to disk.</p>
            </div>
          ) : error ? (
            <div className="h-full flex flex-col items-center justify-center space-y-3 p-8 text-center">
              <div className="w-12 h-12 rounded-full bg-rose-500/10 text-rose-400 flex items-center justify-center">
                <svg className="w-6 h-6" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                  <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M12 8v4m0 4h.01M21 12a9 9 0 11-18 0 9 9 0 0118 0z" />
                </svg>
              </div>
              <p className="text-sm font-semibold text-white">Preview Failed</p>
              <p className="text-xs text-rose-400 max-w-md font-mono bg-[#202020] p-3 rounded border border-rose-900/30">
                {error}
              </p>
            </div>
          ) : preview?.is_restricted && !preview.content ? (
            /* Restricted Executable Binary Screen */
            <div className="h-full flex flex-col items-center justify-center space-y-4 p-8 text-center max-w-md mx-auto">
              <div className="w-16 h-16 rounded-2xl bg-rose-500/10 border border-rose-500/30 text-rose-400 flex items-center justify-center shadow-lg">
                <svg className="w-8 h-8" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                  <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={1.8} d="M12 15v2m-6 4h12a2 2 0 002-2v-6a2 2 0 00-2-2H6a2 2 0 00-2 2v6a2 2 0 002 2zm10-10V7a4 4 0 00-8 0v4h8z" />
                </svg>
              </div>
              <div>
                <h4 className="text-base font-semibold text-white">Restricted Binary Execution Protected</h4>
                <p className="text-xs text-[#A8A8A8] mt-1.5 leading-relaxed">
                  Executable binaries (<span className="text-rose-400 font-mono">.exe, .dll, .sys, .com</span>) cannot be launched or executed directly from the archive viewer.
                </p>
              </div>
              <div className="bg-[#222222] border border-[#333333] rounded-lg p-3 w-full text-left space-y-1.5 text-xs font-mono">
                <div className="flex justify-between text-[#888888]">
                  <span>Target Entry:</span>
                  <span className="text-white truncate max-w-[200px]" title={preview.name}>{preview.name}</span>
                </div>
                <div className="flex justify-between text-[#888888]">
                  <span>Status:</span>
                  <span className="text-rose-400 font-semibold">Strict Execution Lockout</span>
                </div>
                <div className="flex justify-between text-[#888888]">
                  <span>Security Layer:</span>
                  <span className="text-emerald-400 font-medium">Memory Isolation Guard</span>
                </div>
              </div>
              <p className="text-[11px] text-[#666666]">
                To run or inspect this executable, extract the archive to a trusted folder on your machine.
              </p>
            </div>
          ) : preview?.preview_type === "image" && preview.content ? (
            /* Image Preview */
            <div className="h-full flex flex-col items-center justify-center p-6 bg-[#141414] select-none">
              <div className="max-w-full max-h-full flex items-center justify-center p-2 rounded-lg border border-[#2A2A2A] bg-[radial-gradient(#262626_1px,transparent_1px)] [background-size:16px_16px]">
                <img
                  src={preview.content}
                  alt={preview.name}
                  className="max-h-[60vh] max-w-full object-contain rounded shadow-lg"
                />
              </div>
              <div className="mt-3 text-xs text-[#888888] font-mono flex items-center space-x-3">
                <span>{preview.mime_type}</span>
                <span>•</span>
                <span>{formatBytes(preview.size)}</span>
              </div>
            </div>
          ) : preview?.content ? (
            /* Text & Code Viewer with Line Numbers */
            <div className="h-full flex flex-col text-xs font-mono">
              <div className="flex-1 overflow-auto custom-scrollbar p-4 bg-[#141414] text-[#E0E0E0] select-text">
                <pre
                  className={`font-mono text-xs leading-5 ${
                    wrapText ? "whitespace-pre-wrap break-words" : "whitespace-pre"
                  }`}
                >
                  {renderedLines.map((line, idx) => (
                    <div key={idx} className="flex hover:bg-[#202020] transition-colors">
                      <span className="w-12 shrink-0 select-none text-[#555555] text-right pr-4">
                        {idx + 1}
                      </span>
                      <span className="flex-1 font-mono">{line || " "}</span>
                    </div>
                  ))}
                </pre>
                {isCapped && (
                  <div className="mt-4 p-3 rounded-lg bg-[#221D12] border border-amber-500/40 text-amber-300 text-xs flex items-center space-x-2.5 shadow-sm">
                    <span className="text-base shrink-0">⚠️</span>
                    <span>
                      Showing first <strong>3,000</strong> lines of{" "}
                      <strong>{totalLineCount.toLocaleString()}</strong> lines in memory preview. Extract the archive to view the full file.
                    </span>
                  </div>
                )}
              </div>
            </div>
          ) : (
            /* Document / Binary Viewer Card */
            (() => {
              const fileName = preview?.name || "";
              const cat = getFileCategory(fileName);
              const leaf = getLeafName(fileName);
              const ext = leaf.includes(".") ? leaf.split(".").pop()?.toUpperCase() || "FILE" : "FILE";

              if (cat === "pdf") {
                return (
                  <div className="h-full flex flex-col items-center justify-center space-y-5 p-8 text-center max-w-lg mx-auto animate-in fade-in duration-200">
                    <FileFormatIcon fileName={fileName} size="xl" />
                    <div className="space-y-1.5">
                      <div className="inline-flex items-center space-x-1.5 px-3 py-1 rounded-full bg-red-950/40 border border-red-800/50 text-red-400 text-xs font-semibold">
                        <span>Adobe Acrobat PDF Document</span>
                      </div>
                      <h4 className="text-base font-semibold text-white font-mono break-all pt-1">
                        {getLeafName(fileName)}
                      </h4>
                      <p className="text-xs text-[#A8A8A8] leading-relaxed max-w-md mx-auto">
                        This is a compiled vector document. Bayzip has safely isolated and inspected the stream in memory with zero disk footprint.
                      </p>
                    </div>

                    <div className="bg-[#222222] border border-[#333333] rounded-xl p-4 w-full text-left space-y-2 text-xs font-mono">
                      <div className="flex justify-between items-center text-[#888888] pb-1.5 border-b border-[#2C2C2C]">
                        <span>Format Standard:</span>
                        <span className="text-white font-medium">Portable Document Format (PDF)</span>
                      </div>
                      <div className="flex justify-between items-center text-[#888888] pb-1.5 border-b border-[#2C2C2C]">
                        <span>Document Size:</span>
                        <span className="text-emerald-400 font-semibold">{preview ? formatBytes(preview.size) : "0 B"}</span>
                      </div>
                      <div className="flex justify-between items-center text-[#888888]">
                        <span>Inspection Security:</span>
                        <span className="text-[#60CDFF] font-medium">Zero-Disk Sandboxed In-Memory</span>
                      </div>
                    </div>

                    <p className="text-[11px] text-[#777777]">
                      Extract this archive or entry to open and read with Adobe Acrobat, Microsoft Edge, or Google Chrome.
                    </p>
                  </div>
                );
              }

              if (cat === "word") {
                return (
                  <div className="h-full flex flex-col items-center justify-center space-y-5 p-8 text-center max-w-lg mx-auto animate-in fade-in duration-200">
                    <FileFormatIcon fileName={fileName} size="xl" />
                    <div className="space-y-1.5">
                      <div className="inline-flex items-center space-x-1.5 px-3 py-1 rounded-full bg-blue-950/40 border border-blue-800/50 text-blue-400 text-xs font-semibold">
                        <span>Microsoft Word Document</span>
                      </div>
                      <h4 className="text-base font-semibold text-white font-mono break-all pt-1">
                        {getLeafName(fileName)}
                      </h4>
                      <p className="text-xs text-[#A8A8A8] leading-relaxed max-w-md mx-auto">
                        This is a structured Microsoft Word document containing OpenXML formatting, styles, tables, and media.
                      </p>
                    </div>

                    <div className="bg-[#222222] border border-[#333333] rounded-xl p-4 w-full text-left space-y-2 text-xs font-mono">
                      <div className="flex justify-between items-center text-[#888888] pb-1.5 border-b border-[#2C2C2C]">
                        <span>Format Standard:</span>
                        <span className="text-white font-medium">Microsoft Word (.docx / .doc)</span>
                      </div>
                      <div className="flex justify-between items-center text-[#888888] pb-1.5 border-b border-[#2C2C2C]">
                        <span>Document Size:</span>
                        <span className="text-emerald-400 font-semibold">{preview ? formatBytes(preview.size) : "0 B"}</span>
                      </div>
                      <div className="flex justify-between items-center text-[#888888]">
                        <span>Inspection Security:</span>
                        <span className="text-[#60CDFF] font-medium">Zero-Disk Sandboxed In-Memory</span>
                      </div>
                    </div>

                    <p className="text-[11px] text-[#777777]">
                      Extract this archive or entry to open and edit with Microsoft Word, LibreOffice, or Office 365.
                    </p>
                  </div>
                );
              }

              if (cat === "excel") {
                return (
                  <div className="h-full flex flex-col items-center justify-center space-y-5 p-8 text-center max-w-lg mx-auto animate-in fade-in duration-200">
                    <FileFormatIcon fileName={fileName} size="xl" />
                    <div className="space-y-1.5">
                      <div className="inline-flex items-center space-x-1.5 px-3 py-1 rounded-full bg-emerald-950/40 border border-emerald-800/50 text-emerald-400 text-xs font-semibold">
                        <span>Microsoft Excel Spreadsheet</span>
                      </div>
                      <h4 className="text-base font-semibold text-white font-mono break-all pt-1">
                        {getLeafName(fileName)}
                      </h4>
                      <p className="text-xs text-[#A8A8A8] leading-relaxed max-w-md mx-auto">
                        This is a spreadsheet workbook containing grid worksheets, formulas, and tabular data.
                      </p>
                    </div>

                    <div className="bg-[#222222] border border-[#333333] rounded-xl p-4 w-full text-left space-y-2 text-xs font-mono">
                      <div className="flex justify-between items-center text-[#888888] pb-1.5 border-b border-[#2C2C2C]">
                        <span>Format Standard:</span>
                        <span className="text-white font-medium">Microsoft Excel (.xlsx / .xls)</span>
                      </div>
                      <div className="flex justify-between items-center text-[#888888] pb-1.5 border-b border-[#2C2C2C]">
                        <span>File Size:</span>
                        <span className="text-emerald-400 font-semibold">{preview ? formatBytes(preview.size) : "0 B"}</span>
                      </div>
                      <div className="flex justify-between items-center text-[#888888]">
                        <span>Inspection Security:</span>
                        <span className="text-[#60CDFF] font-medium">Zero-Disk Sandboxed In-Memory</span>
                      </div>
                    </div>

                    <p className="text-[11px] text-[#777777]">
                      Extract this archive to view or edit formulas in Microsoft Excel or Google Sheets.
                    </p>
                  </div>
                );
              }

              if (cat === "powerpoint") {
                return (
                  <div className="h-full flex flex-col items-center justify-center space-y-5 p-8 text-center max-w-lg mx-auto animate-in fade-in duration-200">
                    <FileFormatIcon fileName={fileName} size="xl" />
                    <div className="space-y-1.5">
                      <div className="inline-flex items-center space-x-1.5 px-3 py-1 rounded-full bg-orange-950/40 border border-orange-800/50 text-orange-400 text-xs font-semibold">
                        <span>Microsoft PowerPoint Presentation</span>
                      </div>
                      <h4 className="text-base font-semibold text-white font-mono break-all pt-1">
                        {getLeafName(fileName)}
                      </h4>
                      <p className="text-xs text-[#A8A8A8] leading-relaxed max-w-md mx-auto">
                        This is a presentation deck containing slides, transitions, vector art, and graphics.
                      </p>
                    </div>

                    <div className="bg-[#222222] border border-[#333333] rounded-xl p-4 w-full text-left space-y-2 text-xs font-mono">
                      <div className="flex justify-between items-center text-[#888888] pb-1.5 border-b border-[#2C2C2C]">
                        <span>Format Standard:</span>
                        <span className="text-white font-medium">Microsoft PowerPoint (.pptx / .ppt)</span>
                      </div>
                      <div className="flex justify-between items-center text-[#888888] pb-1.5 border-b border-[#2C2C2C]">
                        <span>File Size:</span>
                        <span className="text-emerald-400 font-semibold">{preview ? formatBytes(preview.size) : "0 B"}</span>
                      </div>
                      <div className="flex justify-between items-center text-[#888888]">
                        <span>Inspection Security:</span>
                        <span className="text-[#60CDFF] font-medium">Zero-Disk Sandboxed In-Memory</span>
                      </div>
                    </div>

                    <p className="text-[11px] text-[#777777]">
                      Extract this archive to present slides in Microsoft PowerPoint or Keynote.
                    </p>
                  </div>
                );
              }

              return (
                <div className="h-full flex flex-col items-center justify-center space-y-3 p-8 text-center max-w-md mx-auto">
                  <div className="w-14 h-14 rounded-2xl bg-[#262626] border border-[#3E3E3E] flex items-center justify-center text-[#888888]">
                    <FileFormatIcon fileName={fileName} size="lg" />
                  </div>
                  <div>
                    <h4 className="text-sm font-semibold text-white">Binary Format Inspection</h4>
                    <p className="text-xs text-[#888888] mt-1 leading-relaxed">
                      This file format is binary ({ext}) and requires extraction to be opened by its native application.
                    </p>
                  </div>
                  <div className="text-xs text-[#888888] font-mono bg-[#202020] px-3 py-1.5 rounded border border-[#333333]">
                    Size: <span className="text-white font-semibold">{preview ? formatBytes(preview.size) : "0 B"}</span>
                  </div>
                </div>
              );
            })()
          )}
        </div>

        {/* Bottom Status Bar */}
        <div className="px-4 py-2 bg-[#202020] border-t border-[#3E3E3E] flex items-center justify-between text-xs font-mono text-[#888888] shrink-0">
          <div className="flex items-center space-x-3">
            <span>Size: <span className="text-white">{preview ? formatBytes(preview.size) : "0 B"}</span></span>
            <span>•</span>
            <span>Mode: <span className="text-[#60CDFF]">Zero-Disk Streaming</span></span>
          </div>
          <div className="flex items-center space-x-2">
            <span>Press <kbd className="px-1.5 py-0.5 bg-[#333333] border border-[#444444] rounded text-[10px] text-white">Esc</kbd> to exit</span>
          </div>
        </div>
      </div>
    </div>
  );
}
