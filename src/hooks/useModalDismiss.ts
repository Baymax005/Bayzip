import { useEffect, useCallback, useRef } from "react";

interface ModalStackEntry {
  onCloseRef: React.MutableRefObject<() => void>;
  disabledRef: React.MutableRefObject<boolean>;
}

const MODAL_STACK: ModalStackEntry[] = [];
let keydownBound = false;

function handleGlobalKeyDown(e: KeyboardEvent) {
  if (e.key !== "Escape") return;
  if (MODAL_STACK.length === 0) return;

  // Only inspect the topmost modal so stacked modals never dismiss together
  const top = MODAL_STACK[MODAL_STACK.length - 1];
  e.preventDefault();
  e.stopPropagation();
  if (!top.disabledRef.current) {
    top.onCloseRef.current();
  }
}

function attachGlobalListener() {
  if (!keydownBound) {
    window.addEventListener("keydown", handleGlobalKeyDown);
    keydownBound = true;
  }
}

function detachGlobalListenerIfEmpty() {
  if (keydownBound && MODAL_STACK.length === 0) {
    window.removeEventListener("keydown", handleGlobalKeyDown);
    keydownBound = false;
  }
}

/**
 * Returns true if any modal managed by `useModalDismiss` is currently open.
 */
export function hasOpenModal(): boolean {
  return MODAL_STACK.length > 0;
}

interface UseModalDismissOptions {
  isOpen: boolean;
  onClose: () => void;
  disabled?: boolean;
}

/**
 * Standard hook for LIFO Escape-key dismissal (topmost modal only) and backdrop clicks.
 * Swallows Escape when the topmost modal is disabled so underlying modals never dismiss behind it.
 */
export function useModalDismiss({ isOpen, onClose, disabled = false }: UseModalDismissOptions) {
  const onCloseRef = useRef(onClose);
  const disabledRef = useRef(disabled);
  onCloseRef.current = onClose;
  disabledRef.current = disabled;

  useEffect(() => {
    if (!isOpen) return;

    const entry: ModalStackEntry = { onCloseRef, disabledRef };
    MODAL_STACK.push(entry);
    attachGlobalListener();

    return () => {
      const idx = MODAL_STACK.indexOf(entry);
      if (idx !== -1) {
        MODAL_STACK.splice(idx, 1);
      }
      detachGlobalListenerIfEmpty();
    };
  }, [isOpen]);

  const handleBackdropClick = useCallback(
    (e: React.MouseEvent) => {
      if (e.target === e.currentTarget && !disabledRef.current) {
        onCloseRef.current();
      }
    },
    []
  );

  return { handleBackdropClick };
}
