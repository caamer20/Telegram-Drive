import { listen } from '@tauri-apps/api/event';
import { flushSync } from 'react-dom';
import type { ProfileStore } from '../../services/accountProfiles';
import { AccountScope } from '../../context/AccountScope';
import { useEffect, useRef, useState, type ReactNode } from 'react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { ConfirmProvider } from '../../context/ConfirmContext';
import { SettingsProvider } from '../../context/SettingsContext';
import { MotionPolicyProvider } from '../../context/MotionContext';
import { SupporterProvider } from '../../context/SupporterContext';
import { SyncProvider } from '../../context/SyncContext';
import { ThemeProvider } from '../../context/ThemeContext';
import { UploadChoiceProvider } from '../../context/UploadChoiceContext';
import { UpdateProvider } from '../../context/UpdateContext';
import { EncryptionProvider } from '../../hooks/useEncryption';
import { ErrorBoundary } from './ErrorBoundary';

interface AppProvidersProps {
  children: ReactNode;
}

/**
 * Owns application-wide services and preserves their dependency order.
 *
 * The QueryClient belongs to this mounted application tree rather than the
 * JavaScript module, preventing Fast Refresh from sharing stale cache state
 * across replaced application instances.
 */
export function AppProviders({ children }: AppProvidersProps) {
  const [scope, setScope] = useState(() => ({
    client: createClient(), store: null as ProfileStore | null, generation: 0,
  }));
  const current = useRef(scope);
  useEffect(() => {
    let live = true;
    const subscribed = listen<ProfileStore>('account-switched', ({ payload }) => {
      if (!live) return;
      const previous = current.current;
      previous.client.clear();
      const next = { client: createClient(), store: payload, generation: previous.generation + 1 };
      current.current = next;
      // Remove every account-owned dialog before any replacement IPC resolves.
      // A late reply can only reach the retired query client.
      flushSync(() => setScope(next));
    }).catch(() => undefined);
    return () => {
      live = false;
      void subscribed.then(unlisten => unlisten?.());
    };
  }, []);
  const ownerId = scope.store?.active_owner ?? 'login';

  return (
    <ErrorBoundary>
      <ThemeProvider>
        <SettingsProvider>
          <MotionPolicyProvider>
            <SupporterProvider>
              <AccountScope.Provider value={scope.store}>
                <QueryClientProvider key={ownerId + '/' + scope.generation} client={scope.client}>
                  <ConfirmProvider>
                    <SyncProvider>
                      <EncryptionProvider>
                        <UploadChoiceProvider>
                          <UpdateProvider>{children}</UpdateProvider>
                        </UploadChoiceProvider>
                      </EncryptionProvider>
                    </SyncProvider>
                  </ConfirmProvider>
                </QueryClientProvider>
              </AccountScope.Provider>
            </SupporterProvider>
          </MotionPolicyProvider>
        </SettingsProvider>
      </ThemeProvider>
    </ErrorBoundary>
  );
}
function createClient() {
  return new QueryClient({ defaultOptions: { queries: { refetchOnWindowFocus: false } } });
}
