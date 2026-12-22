import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';

interface MenuPosition {
  x: number;
  y: number;
}

export function useSidebarFolderMenu(enabled: boolean) {
  const [menuPosition, setMenuPosition] = useState<MenuPosition | null>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);

  const openFromTrigger = useCallback((event: React.MouseEvent) => {
    event.stopPropagation();
    if (!triggerRef.current) return;
    const rect = triggerRef.current.getBoundingClientRect();
    setMenuPosition({ x: rect.left, y: rect.bottom + 4 });
  }, []);

  const openFromContextMenu = useCallback((event: React.MouseEvent) => {
    event.preventDefault();
    event.stopPropagation();
    if (enabled) setMenuPosition({ x: event.clientX, y: event.clientY });
  }, [enabled]);

  const runAndClose = useCallback((action?: () => void) => {
    setMenuPosition(null);
    action?.();
  }, []);

  useEffect(() => {
    if (!menuPosition) return;
    const closeOutside = (event: Event) => {
      const target = event.target;
      if (!(target instanceof Node)) return;
      if (menuRef.current?.contains(target) || triggerRef.current?.contains(target)) return;
      setMenuPosition(null);
    };
    const dismiss = () => setMenuPosition(null);
    const onEscape = (event: KeyboardEvent) => {
      if (event.key !== 'Escape') return;
      event.preventDefault();
      dismiss();
      triggerRef.current?.focus();
    };
    window.addEventListener('keydown', onEscape, true);
    window.addEventListener('resize', dismiss);
    window.addEventListener('pointerdown', closeOutside, true);
    window.addEventListener('contextmenu', closeOutside, true);
    return () => {
      window.removeEventListener('keydown', onEscape, true);
      window.removeEventListener('resize', dismiss);
      window.removeEventListener('pointerdown', closeOutside, true);
      window.removeEventListener('contextmenu', closeOutside, true);
    };
  }, [menuPosition]);

  useLayoutEffect(() => {
    if (!menuPosition || !menuRef.current) return;
    const rect = menuRef.current.getBoundingClientRect();
    const x = Math.max(8, Math.min(menuPosition.x, window.innerWidth - rect.width - 8));
    const y = Math.max(8, Math.min(menuPosition.y, window.innerHeight - rect.height - 8));
    if (x !== menuPosition.x || y !== menuPosition.y) setMenuPosition({ x, y });
  }, [menuPosition]);

  return {
    menuPosition,
    menuRef,
    triggerRef,
    openFromTrigger,
    openFromContextMenu,
    runAndClose,
  };
}
