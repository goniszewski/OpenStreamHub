import { useEffect, useRef, useState } from 'react';
import { FolderOpen, RotateCcw } from 'lucide-react';
import type { BindingAction, PluginAction, PluginCondition, PluginValue, StepAction } from './contracts';
import { SelectField } from './controls';
import { useT } from './i18n-react';
import { pluginIssue } from './action-model';
import { isSecretParam, pluginActionIssues, pluginDrawsKey, withPluginParam, pluginActionWith, pluginParamIssue, pluginSecretSet, resolvePluginAction, usablePlugins } from './plugins-model';
import type { PluginLookupValue, PluginManifest, PluginParam } from './plugins-model';
import { usePlugins } from './plugins-context';
import { useVariables } from './variables-context';
import type { Invoke } from './profile-session';

// A plugin action: the plugin and one of its actions, chosen from the installed manifests, and a form the manifest's
// parameter types generate. No plugin-supplied HTML. A plugin that is missing, unusable or too old is said inline and
// the key keeps its settings, so installing or updating the plugin makes it work again. A secret parameter has no
// input: its value is in the Keychain, set in Settings > Plugins.
export function PluginFields({ prefix, action, fader = false, onChange, invoke, hint }: {
  prefix: string; action: PluginAction; fader?: boolean; onChange(action: StepAction, field?: string): void; invoke?: Invoke;
  hint: (summary: string, more: string) => React.ReactNode;
}) {
  const t = useT();
  const id = (name: string) => `${prefix}${name}`;
  const { listing, error, refresh } = usePlugins();
  // On a fader, only the plugins and actions that say they follow one.
  const offered = (manifest: PluginManifest) => (manifest.actions ?? []).filter(item => !fader || item.fader);
  const installed = usablePlugins(listing).filter(manifest => offered(manifest).length > 0);
  const resolved = resolvePluginAction(listing, action);
  const pick = (manifest: PluginManifest) => pluginActionWith(manifest, offered(manifest)[0]?.id ?? '');
  // A fresh pick has no plugin yet: take the first installed one, so the form shows at once.
  const first = installed[0];
  useEffect(() => {
    if (action.plugin === '' && first) onChange(pick(first), 'plugin-id');
  // pick reads only `fader`, which a key keeps.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [action.plugin, first, onChange]);
  const faderProblem = fader && resolved.declared && !resolved.declared.fader && resolved.manifest
    ? t('actions.plugin.notFader', { plugin: resolved.manifest.name, action: resolved.declared.label }) : null;

  const openFolder = invoke ? () => { void invoke('open_plugins_folder').catch(() => {}); } : undefined;
  const folderNote = <p className="fine-print">
    {listing ? t('actions.plugin.folder', { folder: listing.folder }) : error ? t('actions.plugin.listFailed', { error }) : t('actions.plugin.notDesktop')}
    {' '}{openFolder && <button type="button" className="button compact" onClick={openFolder}><FolderOpen size={16} />{t('actions.plugin.openFolder')}</button>}
    {invoke && <button type="button" className="button compact" onClick={refresh}><RotateCcw size={16} />{t('actions.plugin.refresh')}</button>}
  </p>;

  const shapeIssue = action.plugin === '' ? null : pluginIssue(action);
  return <div className="action-fields plugin-fields">
    <label htmlFor={id('plugin-id')}>{t('actions.plugin.plugin')}</label>
    {installed.length === 0 && action.plugin === ''
      ? <p className="fine-print" role="status">{listing ? t('actions.plugin.none') : t('actions.plugin.loading')}</p>
      : <SelectField id={id('plugin-id')} value={action.plugin}
        aria-describedby={resolved.problem ? id('plugin-problem') : undefined}
        onChange={event => {
          const manifest = installed.find(item => item.id === event.target.value);
          if (manifest) onChange(pick(manifest), 'plugin-id');
        }}>
        {installed.map(manifest => <option key={manifest.id} value={manifest.id}>{`${manifest.name} ${manifest.version}`}</option>)}
        {action.plugin !== '' && !installed.some(manifest => manifest.id === action.plugin) &&
          <option value={action.plugin}>{t('actions.plugin.missingOption', { id: action.plugin })}</option>}
      </SelectField>}
    {resolved.manifest && <>
      <label className="spaced-label" htmlFor={id('plugin-action')}>{t('actions.plugin.action')}</label>
      <SelectField id={id('plugin-action')} value={action.action}
        onChange={event => onChange(pluginActionWith(resolved.manifest!, String(event.target.value), action), 'plugin-action')}>
        {offered(resolved.manifest).map(item => <option key={item.id} value={item.id}>{item.label}</option>)}
        {(!resolved.declared || (fader && !resolved.declared.fader)) && <option value={action.action}>{resolved.declared?.label ?? t('actions.plugin.missingOption', { id: action.action })}</option>}
      </SelectField>
    </>}
    {resolved.problem && <p id={id('plugin-problem')} className="field-error" role="alert">{resolved.problem}</p>}
    {!resolved.problem && faderProblem && <p className="field-error" role="alert">{faderProblem}</p>}
    {fader && <p className="fine-print">{t('actions.plugin.faderNote')}</p>}
    {!resolved.problem && shapeIssue && <p className="field-error" role="alert">{shapeIssue}</p>}
    {resolved.declared && <PluginParamsForm id={id} use={action} useKey={`${action.plugin}:${action.action}`} params={resolved.declared.params}
      invoke={invoke} onChange={(next, field) => onChange(next, field)} />}
    {folderNote}
    {hint(t('actions.plugin.hint'), t('actions.plugin.more'))}
  </div>;
}

// The parameter form of a plugin action or plugin condition, generated from the manifest's parameter types: one field per
// parameter (a secret only says whether it is set and where), and the values the manifest does not declare. Changes go
// through withPluginParam, so `variables` stays in step with the text that holds {{.
export function PluginParamsForm<T extends PluginAction | PluginCondition>({ id, use, useKey, params, invoke, onChange }: {
  id(name: string): string; use: T; useKey: string; params: PluginParam[] | undefined; invoke?: Invoke; onChange(next: T, field: string): void;
}) {
  const { listing, refresh } = usePlugins();
  const declared = useVariables().map(variable => variable.name);
  const target = 'action' in use ? { kind: 'action', target: use.action } : { kind: 'condition', target: use.condition };
  const pluginName = listing?.plugins.find(item => item.manifest?.id === use.plugin)?.manifest?.name ?? use.plugin;
  const extra = pluginActionIssues({ params }, use, declared).filter(issue => issue.startsWith('The plugin has no parameter'));
  return <>
    {params?.map(param => isSecretParam(param)
      ? <SecretParamNote key={`${useKey}:${param.id}`} id={id(`plugin-param-${param.id}`)} param={param}
        plugin={use.plugin} set={pluginSecretSet(listing, use.plugin, param.id)} value={use.params?.[param.id]} invoke={invoke}
        onDrop={() => onChange(withPluginParam(use, param, undefined), `plugin-param-${param.id}`)} onStored={refresh} />
      : <PluginParamField key={`${useKey}:${param.id}`} id={id(`plugin-param-${param.id}`)} param={param}
        value={use.params?.[param.id]} issue={pluginParamIssue(param, use.params?.[param.id], declared)}
        lookup={param.lookup && param.type === 'text' && invoke
          ? { invoke, plugin: use.plugin, pluginName, ...target, params: use.params ?? {} } : undefined}
        onChange={value => onChange(withPluginParam(use, param, value), `plugin-param-${param.id}`)} />)}
    {extra.map(issue => <p key={issue} className="field-error" role="alert">{issue}</p>)}
  </>;
}

// A secret: whether the Keychain holds it and where to set it. A value the profile still carries (saved before secrets
// moved to the Keychain) is offered a move: dropped from the draft, which the user saves, and stored in the Keychain.
// The draft is changed at the click, never when the Keychain answers: by then `onDrop` would apply an older draft and
// undo whatever was edited meanwhile. A failed store says so, and Undo brings the value back into the draft.
function SecretParamNote({ id, param, plugin, set, value, invoke, onDrop, onStored }: {
  id: string; param: PluginParam; plugin: string; set: boolean | null | undefined; value: PluginValue | undefined; invoke?: Invoke;
  onDrop(): void; onStored(): void;
}) {
  const t = useT();
  const [error, setError] = useState<string | null>(null);
  const [done, setDone] = useState<'moving' | 'moved' | 'dropped' | null>(null);
  // The Keychain already holds a value: moving would replace it, so that takes a second, explicit step.
  const [confirming, setConfirming] = useState(false);
  const status = set === undefined ? '' : ` ${t(set === null ? 'actions.plugin.secretUnknown' : set ? 'actions.plugin.secretSet' : 'actions.plugin.secretNotSet')}`;
  const movable = !!invoke && typeof value === 'string';
  const move = () => {
    if (typeof value !== 'string' || !invoke) return;
    setError(null);
    setDone('moving');
    onDrop();
    invoke('set_plugin_secret', { plugin, param: param.id, value })
      .then(() => { setDone('moved'); onStored(); })
      .catch((reason: unknown) => { setDone(null); setError(String(reason)); });
  };
  const drop = () => { setError(null); setDone('dropped'); onDrop(); };
  return <>
    <label className="spaced-label" htmlFor={id}>{param.label}</label>
    <p id={id} className="fine-print" role="note">{t('actions.plugin.secret')}{status}</p>
    {value !== undefined && <div className="field-error" role="alert">
      <p>{t('actions.plugin.secretInProfile', { label: param.label })}</p>
      {set === true ? <>
        <button type="button" className="button compact primary" onClick={drop}>{t('actions.plugin.secretDrop')}</button>
        {movable && !confirming && <button type="button" className="button compact" onClick={() => setConfirming(true)}>{t('actions.plugin.secretReplace')}</button>}
        {movable && confirming && <p>{t('actions.plugin.secretReplaceConfirm', { label: param.label })}{' '}
          <button type="button" className="button compact danger" onClick={move}>{t('actions.plugin.secretReplaceYes')}</button>{' '}
          <button type="button" className="button compact" onClick={() => setConfirming(false)}>{t('actions.plugin.secretReplaceNo')}</button></p>}
      </> : <>
        {movable && <button type="button" className="button compact" onClick={move}>{t('actions.plugin.secretMove')}</button>}
        <button type="button" className="button compact" onClick={drop}>{t('actions.plugin.secretDrop')}</button>
      </>}
    </div>}
    {done && value === undefined && <p className="fine-print" role="status">{t(done === 'moving' ? 'actions.plugin.secretMoving' : done === 'moved' ? 'actions.plugin.secretMoved' : 'actions.plugin.secretDropped')}</p>}
    {error && <p className="field-error" role="alert">{t('actions.plugin.secretMoveFailed', { error })}</p>}
  </>;
}

// Where a lookup parameter's suggestions come from: the plugin, the action or condition, and its other parameters as
// the editor holds them (the app sends only the declared ones that are not secret).
interface LookupSource {
  invoke: Invoke; plugin: string; pluginName: string; kind: string; target: string; params: Record<string, PluginValue>;
}

type LookupState = { status: 'idle' } | { status: 'loading' } | { status: 'ready'; values: PluginLookupValue[] } |
  { status: 'failed'; error: string };

// The suggestions for one lookup parameter, asked for when the field is first focused or the user asks again. The
// plugin may have to start first, so the answer can take a few seconds; an answer for parameters that have changed
// since is dropped, and the next focus asks again.
function useLookup(source: LookupSource | undefined, param: string) {
  const [state, setState] = useState<LookupState>({ status: 'idle' });
  const others = source ? Object.fromEntries(Object.entries(source.params).filter(([name]) => name !== param)) : {};
  const key = source ? JSON.stringify([source.plugin, source.kind, source.target, param, others]) : '';
  const asked = useRef<string | null>(null);
  const current = useRef(key);
  current.current = key;
  useEffect(() => { asked.current = null; setState({ status: 'idle' }); }, [key]);
  const load = (again = false) => {
    if (!source || (!again && asked.current === key)) return;
    asked.current = key;
    setState({ status: 'loading' });
    source.invoke<PluginLookupValue[]>('plugin_lookup', { plugin: source.plugin, kind: source.kind, target: source.target, param, params: others })
      .then(values => { if (current.current === key) setState({ status: 'ready', values }); })
      .catch((reason: unknown) => { if (current.current === key) setState({ status: 'failed', error: String(reason) }); });
  };
  return { state, load };
}

function LookupNote({ id, source, state, load }: {
  id: string; source: LookupSource; state: LookupState; load(again?: boolean): void;
}) {
  const t = useT();
  const plugin = source.pluginName;
  const button = (label: string) => <>{' '}<button type="button" className="button compact" onClick={() => load(true)}>
    <RotateCcw size={16} />{label}</button></>;
  switch (state.status) {
    case 'idle':
      return <p className="fine-print">{button(t('actions.plugin.lookupLoad'))}</p>;
    case 'loading':
      return <p className="fine-print" role="status">{t('actions.plugin.lookupLoading', { plugin })}</p>;
    case 'ready':
      return <p id={id} className="fine-print" role="status">
        {state.values.length > 0 ? t('actions.plugin.lookupReady', { count: state.values.length, plugin }) : t('actions.plugin.lookupNone', { plugin })}
        {button(t('actions.plugin.lookupRefresh'))}
      </p>;
    case 'failed':
      return <p className="field-error" role="alert">{t('actions.plugin.lookupFailed', { plugin, error: state.error })}
        {button(t('actions.plugin.lookupRefresh'))}</p>;
  }
}

function PluginParamField({ id, param, value, issue, lookup, onChange }: {
  id: string; param: PluginParam; value: PluginValue | undefined; issue: string | null; lookup?: LookupSource;
  onChange(value: PluginValue | undefined): void;
}) {
  const suggestions = useLookup(lookup, param.id);
  const values = suggestions.state.status === 'ready' ? suggestions.state.values : [];
  const t = useT();
  const described = issue ? `${id}-error` : param.variables ? `${id}-note` : undefined;
  const label = `${param.label}${param.required ? '' : ` ${t('actions.plugin.optional')}`}`;
  const error = issue && <p id={`${id}-error`} className="field-error" role="alert">{issue}</p>;
  switch (param.type) {
    case 'bool':
      return <><label className="setting-toggle spaced-label"><input id={id} type="checkbox" checked={value === true}
        onChange={event => onChange(event.target.checked)} />{param.label}</label>{error}</>;
    case 'choice':
      return <>
        <label className="spaced-label" htmlFor={id}>{label}</label>
        <SelectField id={id} value={typeof value === 'string' ? value : ''} aria-describedby={described}
          onChange={event => onChange(event.target.value === '' ? undefined : String(event.target.value))}>
          {!param.required && <option value="">{t('actions.plugin.notSet')}</option>}
          {param.required && typeof value !== 'string' && <option value="">{t('actions.plugin.choose')}</option>}
          {(param.choices ?? []).map(choice => <option key={choice.id} value={choice.id}>{choice.label}</option>)}
        </SelectField>
        {error}
      </>;
    case 'number':
      return <>
        <label className="spaced-label" htmlFor={id}>{label}</label>
        <input id={id} type="number" inputMode="decimal" min={param.min} max={param.max} value={typeof value === 'number' ? value : ''}
          aria-invalid={!!issue} aria-describedby={described}
          onChange={event => {
            const text = event.target.value.trim();
            const number = Number(text);
            onChange(text === '' ? undefined : Number.isFinite(number) ? number : undefined);
          }} />
        {error}
      </>;
    case 'text':
      return <>
        <label className="spaced-label" htmlFor={id}>{label}</label>
        <input id={id} type="text" spellCheck={false} autoCapitalize="off" autoCorrect="off"
          value={typeof value === 'string' ? value : ''} aria-invalid={!!issue} aria-describedby={described}
          list={lookup ? `${id}-values` : undefined} onFocus={lookup ? () => suggestions.load() : undefined}
          onChange={event => onChange(event.target.value === '' && !param.required ? undefined : event.target.value)} />
        {lookup && <datalist id={`${id}-values`}>
          {values.map((item, index) => <option key={index} value={item.value}>{item.label === item.value ? undefined : item.label}</option>)}
        </datalist>}
        {error}
        {lookup && <LookupNote id={`${id}-lookup`} source={lookup} state={suggestions.state} load={suggestions.load} />}
        {param.variables && <p id={`${id}-note`} className="fine-print">{t('actions.plugin.variables')}</p>}
      </>;
  }
}

// The inspector's line on a key whose first binding runs a plugin action that draws its keys. The editor cannot know
// what the plugin will draw, so the key shows its own face here, as it does in Test, before the plugin's first image
// and after the plugin stops. With a binding for one device's serial, which binding a module runs depends on its
// serial (an exact one hides a wildcard), so the line says the plugin may draw the key when any binding would.
// On a dial function (`dial`), the same line about the dial screen while that function is current.
export function PluginKeyNote({ bindings, dial = false }: { bindings: { serial_number?: string; action: BindingAction }[]; dial?: boolean }) {
  const t = useT();
  const { listing } = usePlugins();
  if (bindings.some(binding => binding.serial_number)) {
    return bindings.some(binding => pluginDrawsKey(listing, binding.action))
      ? <p className="fine-print plugin-draws-key">{t(dial ? 'inspector.pluginMayDrawDial' : 'inspector.pluginMayDrawKey')}</p> : null;
  }
  return pluginDrawsKey(listing, bindings[0]?.action)
    ? <p className="fine-print plugin-draws-key">{t(dial ? 'inspector.pluginDrawsDial' : 'inspector.pluginDrawsKey')}</p> : null;
}
