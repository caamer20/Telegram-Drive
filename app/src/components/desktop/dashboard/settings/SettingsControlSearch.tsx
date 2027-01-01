import { useEffect, useRef } from 'react';
import { useTranslation } from 'react-i18next';
import type { SettingsTab } from '../SettingsModal';

import { useSettings } from '../../../../context/SettingsContext';
import { settingAvailable, sections, advanced, focusSetting } from './settingsTargets';

export default function SettingsControlSearch({ query, noCategory, openTab }: {
    query: string;
    noCategory: boolean;
    openTab: (tab: SettingsTab, advanced: boolean) => void;
}) {
    const { t, i18n } = useTranslation();
    const { settings } = useSettings();
    const results = useRef<HTMLDivElement>(null);
    const cleanup = useRef<() => void>(() => {});
    useEffect(() => () => cleanup.current(), []);
    const fold = (value: string) => value.toLocaleLowerCase(i18n.resolvedLanguage).normalize('NFKC');
    const matches = Object.entries(sections).flatMap(([section, keys]) =>
        keys.filter(key => settingAvailable(key, settings.strictUploadOrder) && fold(t(key)).includes(fold(query.trim()))).map(key => ({key, tab:section as SettingsTab})));
    function focus(tab: SettingsTab, key: string) {
        cleanup.current();
        const dialog = results.current?.closest<HTMLElement>('[role=dialog]');
        if (!dialog) return;
        cleanup.current = focusSetting(dialog, tab, t(key), key === 'v5.layout');
        openTab(tab, advanced.has(key));
    }
    return <div ref={results}>{matches.map(({key,tab}) => <button key={key} type="button" onClick={() => focus(tab,key)}
        className="quiet-control mb-0.5 block w-full px-3 py-2 text-start text-sm text-app-text-secondary">{t(key)}</button>)}
        {noCategory && !matches.length && <p role="status" className="px-2 py-3 text-metadata text-app-text-secondary">{t('settings.no_categories')}</p>}
    </div>;
}
