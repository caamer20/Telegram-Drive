import { createContext, useContext, useState, type ReactNode } from 'react';
import { useIsPresent } from 'framer-motion';
import { useActionScope } from '../../../../../hooks/useActionScope';

// Only the per-dialog edits and pending writes outlive a pane. Generated
// credentials must never enter persisted settings or a module-level cache.
function useServiceDraft() {
    const [port, setPort] = useState<string | null>(null);
    const [credential, setCredential] = useState<string | null>(null);
    const [saving, setSaving] = useState(false);
    const [generating, setGenerating] = useState(false);
    return { port, setPort, credential, setCredential, saving, setSaving, generating, setGenerating };
}

type Session = {
    rest: ReturnType<typeof useServiceDraft>;
    webdav: ReturnType<typeof useServiceDraft>;
    capture: ReturnType<typeof useActionScope>;
    open: boolean;
};

const SessionContext = createContext<Session | null>(null);

export function SettingsSession({ children }: { children: ReactNode }) {
    const open = useIsPresent();
    const capture = useActionScope(open ? 'settings' : null);
    const rest = useServiceDraft();
    const webdav = useServiceDraft();
    return <SessionContext.Provider value={{ open, capture, rest, webdav }}>{children}</SessionContext.Provider>;
}

export function useSettingsSession() {
    const session = useContext(SessionContext);
    const present = useIsPresent();
    if (!session) throw new Error('Settings tab outside its dialog');
    return { ...session, active: session.open && present };
}
