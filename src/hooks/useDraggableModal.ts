import { useState, useEffect, useRef, useCallback } from "react";

export interface UseDraggableModalOptions {
  isOpen: boolean;
  initialX?: number;
  initialY?: number;
  boundaryMarginX?: number;
  boundaryMarginY?: number;
  modalRef?: React.RefObject<HTMLDivElement | null>;
}

export function useDraggableModal({
  isOpen,
  initialX = 0,
  initialY = 0,
  boundaryMarginX = 140,
  boundaryMarginY = 100,
  modalRef,
}: UseDraggableModalOptions) {
  const [position, setPosition] = useState<{ x: number; y: number }>({
    x: initialX,
    y: initialY,
  });
  const [isDragging, setIsDragging] = useState(false);
  const dragStartRef = useRef<{
    startX: number;
    startY: number;
    posX: number;
    posY: number;
  }>({
    startX: 0,
    startY: 0,
    posX: 0,
    posY: 0,
  });

  const clampPosition = useCallback(
    (x: number, y: number): { x: number; y: number } => {
      const el = modalRef?.current;
      const vw = window.innerWidth;
      const vh = window.innerHeight;
      if (el) {
        const rect = el.getBoundingClientRect();
        // Keep the modal header and a usable margin inside the viewport
        const maxOffsetX = Math.max(0, (vw - rect.width) / 2 + Math.min(rect.width * 0.4, vw / 2 - 100));
        const maxOffsetY = Math.max(0, (vh - rect.height) / 2 - 16);
        return {
          x: Math.max(-maxOffsetX, Math.min(maxOffsetX, x)),
          y: Math.max(-maxOffsetY, Math.min(maxOffsetY, y)),
        };
      }
      const maxOffsetX = Math.max(0, vw / 2 - boundaryMarginX);
      const maxOffsetY = Math.max(0, vh / 2 - boundaryMarginY);
      return {
        x: Math.max(-maxOffsetX, Math.min(maxOffsetX, x)),
        y: Math.max(-maxOffsetY, Math.min(maxOffsetY, y)),
      };
    },
    [modalRef, boundaryMarginX, boundaryMarginY]
  );

  // Reset position on fresh open and cancel active drag on close
  useEffect(() => {
    if (isOpen) {
      setPosition({ x: initialX, y: initialY });
    } else {
      setIsDragging(false);
    }
  }, [isOpen, initialX, initialY]);

  // Re-clamp when viewport resizes while open
  useEffect(() => {
    if (!isOpen) return;
    const handleResize = () => {
      setPosition((prev) => clampPosition(prev.x, prev.y));
    };
    window.addEventListener("resize", handleResize);
    return () => window.removeEventListener("resize", handleResize);
  }, [isOpen, clampPosition]);

  // Global mousemove, mouseup, blur, and Escape listeners during drag
  useEffect(() => {
    if (!isDragging) return;

    const handleMouseMove = (e: MouseEvent) => {
      const deltaX = e.clientX - dragStartRef.current.startX;
      const deltaY = e.clientY - dragStartRef.current.startY;
      const next = clampPosition(
        dragStartRef.current.posX + deltaX,
        dragStartRef.current.posY + deltaY
      );
      setPosition(next);
    };

    const stopDragging = () => {
      setIsDragging(false);
    };

    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        setIsDragging(false);
      }
    };

    window.addEventListener("mousemove", handleMouseMove);
    window.addEventListener("mouseup", stopDragging);
    window.addEventListener("blur", stopDragging);
    window.addEventListener("keydown", handleKeyDown);
    return () => {
      window.removeEventListener("mousemove", handleMouseMove);
      window.removeEventListener("mouseup", stopDragging);
      window.removeEventListener("blur", stopDragging);
      window.removeEventListener("keydown", handleKeyDown);
    };
  }, [isDragging, clampPosition]);

  const handleMouseDown = (e: React.MouseEvent) => {
    // Ignore clicks on buttons, inputs, selects, or interactive elements
    const target = e.target as HTMLElement;
    if (
      target.closest("button") ||
      target.closest("input") ||
      target.closest("select") ||
      target.closest("a") ||
      target.closest("[data-no-drag]")
    ) {
      return;
    }

    setIsDragging(true);
    dragStartRef.current = {
      startX: e.clientX,
      startY: e.clientY,
      posX: position.x,
      posY: position.y,
    };
  };

  const resetPosition = () => {
    setPosition({ x: 0, y: 0 });
  };

  const isDisplaced = position.x !== 0 || position.y !== 0;

  return {
    position,
    isDragging,
    handleMouseDown,
    resetPosition,
    isDisplaced,
  };
}
