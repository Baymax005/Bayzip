import { useState, useEffect, useRef } from "react";
import { formatBytes } from "../utils/format";

export { formatBytes };

export function formatEtaDuration(seconds: number): string {
  if (seconds <= 0) return "Finishing...";
  if (seconds < 60) return `${seconds}s`;
  if (seconds < 3600) {
    const m = Math.floor(seconds / 60);
    const s = seconds % 60;
    return `${m}m ${s}s`;
  }
  const h = Math.floor(seconds / 3600);
  const m = Math.floor((seconds % 3600) / 60);
  return `${h}h ${m}m`;
}

interface DynamicThroughputOptions {
  isActive: boolean;
  bytesProcessed: number;
  totalBytes: number;
}

interface DynamicThroughputResult {
  speedText: string | null;
  etaText: string | null;
  speedBytesPerSec: number;
  remainingSeconds: number | null;
}

interface Sample {
  time: number;
  bytes: number;
}

const IDLE_RESULT: DynamicThroughputResult = {
  speedText: null,
  etaText: null,
  speedBytesPerSec: 0,
  remainingSeconds: null,
};

/**
 * High-precision dynamic throughput and real-time countdown ETA hook.
 *
 * All ref updates and EMA/ETA calculations run inside effects so render stays pure,
 * and progress resets (e.g. separateArchives moving to the next item) cleanly restart sampling.
 */
export function useDynamicThroughput({
  isActive,
  bytesProcessed,
  totalBytes,
}: DynamicThroughputOptions): DynamicThroughputResult {
  const [result, setResult] = useState<DynamicThroughputResult>(IDLE_RESULT);

  const startTimeRef = useRef<number | null>(null);
  const samplesRef = useRef<Sample[]>([]);
  const smoothedSpeedRef = useRef<number>(0);
  const lastBytesRef = useRef<number>(0);
  const lastBytesTimeRef = useRef<number>(0);
  const targetCompletionTimeRef = useRef<number | null>(null);
  const lastEtaSecRef = useRef<number | null>(null);
  const latestBytesRef = useRef<number>(bytesProcessed);
  const latestTotalRef = useRef<number>(totalBytes);

  useEffect(() => {
    latestTotalRef.current = totalBytes;
  }, [totalBytes]);

  useEffect(() => {
    latestBytesRef.current = bytesProcessed;
    if (!isActive) return;

    const now = Date.now();
    // Progress restarted (e.g. separateArchives moving to item 2..N)
    if (startTimeRef.current === null || bytesProcessed < lastBytesRef.current) {
      startTimeRef.current = now;
      lastBytesTimeRef.current = now;
      lastBytesRef.current = bytesProcessed;
      samplesRef.current = [{ time: now, bytes: bytesProcessed }];
      smoothedSpeedRef.current = 0;
      targetCompletionTimeRef.current = null;
      lastEtaSecRef.current = null;
      setResult(IDLE_RESULT);
      return;
    }

    if (bytesProcessed > lastBytesRef.current) {
      lastBytesRef.current = bytesProcessed;
      lastBytesTimeRef.current = now;
      samplesRef.current.push({ time: now, bytes: bytesProcessed });

      // Keep sliding window within last 2.0 seconds
      const cutoff = now - 2000;
      samplesRef.current = samplesRef.current.filter((s) => s.time >= cutoff);
    }
  }, [isActive, bytesProcessed]);

  useEffect(() => {
    if (!isActive) {
      startTimeRef.current = null;
      samplesRef.current = [];
      smoothedSpeedRef.current = 0;
      lastBytesRef.current = 0;
      lastBytesTimeRef.current = 0;
      targetCompletionTimeRef.current = null;
      lastEtaSecRef.current = null;
      setResult(IDLE_RESULT);
      return;
    }

    const computeAndPublish = () => {
      const currentBytes = latestBytesRef.current;
      const currentTotal = latestTotalRef.current;
      const startTime = startTimeRef.current;

      if (currentBytes <= 0 || startTime === null) {
        setResult(IDLE_RESULT);
        return;
      }

      const now = Date.now();
      const totalElapsed = (now - startTime) / 1000;
      if (totalElapsed < 0.4) {
        setResult(IDLE_RESULT);
        return;
      }

      const samples = samplesRef.current;
      let instantSpeed = 0;
      if (samples.length >= 2) {
        const oldest = samples[0];
        const newest = samples[samples.length - 1];
        const dt = (newest.time - oldest.time) / 1000;
        const db = newest.bytes - oldest.bytes;
        if (dt >= 0.25 && db > 0) {
          instantSpeed = db / dt;
        }
      }

      if (instantSpeed > 0) {
        if (smoothedSpeedRef.current <= 0) {
          smoothedSpeedRef.current = instantSpeed;
        } else {
          smoothedSpeedRef.current = smoothedSpeedRef.current * 0.65 + instantSpeed * 0.35;
        }
      } else if (smoothedSpeedRef.current <= 0 && totalElapsed >= 0.5) {
        smoothedSpeedRef.current = currentBytes / totalElapsed;
      }

      // Smooth decay if no new bytes arrived in > 500ms (e.g. disk write flush or worker thread join)
      const idleMs = now - lastBytesTimeRef.current;
      let activeSpeed = smoothedSpeedRef.current;
      if (idleMs > 500) {
        const idleSec = idleMs / 1000;
        const decay = Math.max(0.08, 1 - (idleSec - 0.5) * 0.35);
        activeSpeed = smoothedSpeedRef.current * decay;
      }

      const speedFormatted = activeSpeed > 0 ? `${formatBytes(activeSpeed)}/s` : null;

      let etaFormatted: string | null = null;
      let remainingSeconds: number | null = null;

      if (currentTotal > 0) {
        const remainingBytes = Math.max(0, currentTotal - currentBytes);
        if (remainingBytes <= 0) {
          etaFormatted = "Finishing...";
          remainingSeconds = 0;
        } else if (activeSpeed > 0) {
          const rawEtaSec = Math.max(1, Math.round(remainingBytes / activeSpeed));

          if (idleMs <= 500) {
            const smoothEta =
              lastEtaSecRef.current === null
                ? rawEtaSec
                : Math.round(lastEtaSecRef.current * 0.6 + rawEtaSec * 0.4);
            targetCompletionTimeRef.current = now + smoothEta * 1000;
            lastEtaSecRef.current = smoothEta;
            remainingSeconds = smoothEta;
          } else if (targetCompletionTimeRef.current !== null) {
            const msLeft = targetCompletionTimeRef.current - now;
            remainingSeconds = Math.round(msLeft / 1000);
          } else {
            remainingSeconds = rawEtaSec;
          }

          if (remainingSeconds <= 0) {
            etaFormatted = "Finishing...";
          } else if (remainingSeconds <= 1 && currentBytes / currentTotal >= 0.7) {
            etaFormatted = "Finishing...";
          } else {
            etaFormatted = formatEtaDuration(remainingSeconds);
          }
        } else {
          etaFormatted = "Finishing...";
        }
      }

      setResult({
        speedText: speedFormatted,
        etaText: etaFormatted,
        speedBytesPerSec: activeSpeed,
        remainingSeconds,
      });
    };

    computeAndPublish();
    const timer = setInterval(computeAndPublish, 200);
    return () => clearInterval(timer);
  }, [isActive]);

  return result;
}
