import React, { useCallback, useEffect, useMemo, useState } from 'react';
import {
  Alert, Badge, Button, Checkbox, Descriptions, Divider, Drawer, Empty, Flex, Form,
  Grid, Input, InputNumber, Popconfirm, Radio, Segmented, Select, Space, Switch,
  Table, Tabs, Tag, Tooltip, Typography,
} from 'antd';
import { request } from '@1flowbase/plugin-settings';

type SubjectKind = 'model_provider_instance' | 'agent_flow';
type RuleKind = 'builtin' | 'custom_regex';
type RuleMode = 'all_enabled' | 'selected_rules';

interface BuiltinDescriptor {
  builtin_code: string; category: string; placeholder_kind: string; default_enabled: boolean;
  display_name_zh: string; display_name_en: string; description_zh: string; description_en: string;
}
interface MaskingRule {
  rule_id: string; name: string; kind: RuleKind; builtin_code?: string;
  placeholder_kind: string; pattern?: string; enabled: boolean; priority: number;
}
interface SubjectBinding {
  binding_id: string; subject_kind: SubjectKind; subject_id: string; subject_name: string;
  enabled: boolean; restore_output: boolean; rule_mode: RuleMode; rule_ids: string[];
}
interface ModelInstanceSubject {
  instance_id: string; display_name: string; provider_code: string; protocol: string;
  status: string; enabled_model_ids: string[]; binding: SubjectBinding | null;
}
interface AgentFlowSubject {
  application_id: string; name: string; status: string; binding: SubjectBinding | null;
}
interface UnifiedSubjectRow {
  subject_kind: SubjectKind; subject_id: string; name: string;
  badges: Array<{ kind: 'provider' | 'protocol' | 'status'; label: string; color?: string }>; binding: SubjectBinding | null;
}
interface PreviewHit {
  rule_id: string; rule_name: string; placeholder_kind: string; placeholder: string;
  original_len: number; prefix_hint: string; hit_count: number;
}
interface PreviewResult {
  masked_text: string; restored_text?: string | null; hits: PreviewHit[]; total_hits: number;
}
interface LogMatch {
  rule_id: string; rule_name: string; placeholder_kind: string; placeholder: string;
  original_len: number; prefix_hint: string; hit_count: number; restored_count: number;
  masked_snippet: string;
}
interface LogEntry {
  log_id: string; workspace_id: string; flow_run_id?: string | null;
  application_id?: string | null; provider_instance_id?: string | null;
  subject_kind: SubjectKind; subject_id: string; subject_name: string;
  model_id: string; protocol: string; restore_enabled: boolean;
  hit_count: number; restored_count: number; matched_rules: LogMatch[]; created_at: string;
}
interface SyncReceipt { policy_version: number; enabled_rule_count: number; active_subject_count: number; }
interface ApiEnvelope { success: boolean; error?: { code: string; status?: number; details?: { message?: string } }; sync?: SyncReceipt; }
interface StateResponse extends ApiEnvelope {
  workspace_id?: string; enabled?: boolean; allowlist?: string[];
  rules?: MaskingRule[]; builtin_catalog?: BuiltinDescriptor[]; subject_bindings?: SubjectBinding[];
}
interface SubjectsResponse extends ApiEnvelope {
  model_provider_instances?: ModelInstanceSubject[]; agent_flows?: AgentFlowSubject[];
}
interface LogsResponse extends ApiEnvelope { items?: LogEntry[]; next_cursor?: string | null; }
interface PreviewResponse extends ApiEnvelope {
  masked_text?: string; restored_text?: string | null; hits?: PreviewHit[]; total_hits?: number;
}
interface SettingsPageContext { ui?: { locale?: string }; workspace?: { id?: string }; }

const API_ROOT = '/api/console/managed-services/privacy-masking';

const COPY = {
  zh: {
    title: '隐私脱敏',
    subtitle: '在模型调用发往外部供应商前自动识别并替换为确定性占位符，默认开启双向还原。',
    masterLabel: '工作区脱敏总开关', enabled: '已启用', disabled: '已停用', refresh: '刷新',
    tabRules: '脱敏规则', tabSubjects: '脱敏主体', tabLogs: '脱敏日志',
    allCategories: '全部分类', catSecrets: '密钥与凭证', catPersonal: '个人隐私',
    catCrypto: '加密钱包', catNetwork: '网络地址', catCustom: '自定义正则',
    searchRulesPlaceholder: '按规则名称、占位符类型或正则表达式搜索',
    addCustomRule: '新增自定义正则', allowlistBtn: '白名单设置', liveTestBtn: '在线试一试',
    colRuleName: '规则名称', colPlaceholder: '占位符类型', colSource: '来源与分类',
    colPriority: '优先级', colStatus: '启用', colActions: '操作',
    tagBuiltin: '内置', tagCustom: '自定义', edit: '编辑', delete: '删除',
    deleteRuleConfirm: '确定删除该自定义正则规则吗？已引用该规则的主体绑定也会同步移除。',
    builtinReadOnlyHint: '内置规则可切换启停',
    drawerCreateRule: '新增自定义正则规则', drawerEditRule: '编辑自定义正则规则',
    fieldRuleName: '规则名称', fieldRuleNamePlaceholder: '例如：内部工号 / 客户订单密钥',
    fieldPlaceholderKind: '占位符类型标识',
    fieldPlaceholderKindHelp: '仅使用大写字母、数字与下划线，最终生成格式：{{标识_8位标签}}',
    fieldPattern: '正则表达式',
    fieldPatternHelp: '采用线性时间正则引擎（无回溯风险），不支持匹配空串；如包含捕获组 (...)，仅替换第 1 捕获组。',
    fieldPriority: '匹配优先级', fieldPriorityHelp: '数值越小越优先匹配', fieldEnableNow: '保存后立即启用',
    inlineTestTitle: '保存前验证正则', inlineTestPlaceholder: '输入包含待匹配敏感信息的测试文本...',
    runDraftTest: '验证当前正则', save: '保存并同步', cancel: '取消',
    allowlistTitle: '脱敏白名单',
    allowlistDesc: '每行填写一个豁免值（不区分大小写精确匹配）。命中白名单的文本将不会被任何脱敏规则替换。',
    allowlistPlaceholder: '每行一个豁免值，例如：\nsk-demo-public-example-1234567890\nops@public.company.com',
    liveTestTitle: '在线脱敏与还原预览',
    liveTestDesc: '使用当前工作区所有已启用规则与白名单执行宿主真实引擎预览，不会产生脱敏日志。',
    fillSample: '填入综合示例', liveTestInput: '待检测文本', liveTestRestore: '模拟双向还原',
    runPreview: '运行脱敏预览', previewMaskedLabel: '脱敏后文本（发往上游模型）',
    previewRestoredLabel: '双向还原结果（返回给用户）', previewHitsTitle: '命中明细',
    previewNoHits: '未命中任何已启用规则',
    subjectsChainNote: '按路由链顺序执行：命中多个主体时依次执行 Agent-Flow → 模型实例，双向还原按逆序（LIFO）自动解开。开启「双向还原」时流式输出与数据库均保存还原结果；关闭时则保持占位符脱敏入库。',
    subjectModelInstances: '模型实例', subjectAgentFlows: 'Agent-Flow',
    colSubjectName: '主体名称', colMaskingSwitch: '脱敏开关', colRestoreSwitch: '双向还原', colRuleScope: '生效规则',
    restoreOnTip: '开启：输出自动还原并正常入库；关闭：保留占位符脱敏入库',
    restoreOn: '双向还原', restoreOff: '脱敏入库', ruleScopeAll: '全部已启用规则',
    ruleScopeSelected: (n: number) => `指定 ${n} 条规则`, ruleScopeUnbound: '未配置',
    configure: '配置', unbind: '清除绑定', unbindConfirm: '确定清除该主体的脱敏绑定吗？',
    subjectDrawerTitle: '配置脱敏主体', fieldRuleMode: '规则适用范围',
    fieldRuleModeAll: '应用全部已启用规则', fieldRuleModeSelected: '仅应用指定规则',
    fieldSelectRules: '选择生效规则', filterSubjectKind: '主体类型', filterAll: '全部',
    filterPlaceholderKind: '占位符类型', filterFlowRunId: 'Flow Run ID',
    queryBtn: '查询', resetBtn: '重置', loadMore: '加载更多',
    colTime: '时间', colLogSubject: '脱敏主体与模型', colRestoreMode: '还原策略',
    colCounts: '命中 / 还原', colMatchedSummary: '命中规则摘要', detailBtn: '详情',
    logDetailTitle: '脱敏日志详情',
    logZeroPlaintextNote: '为保障数据安全，脱敏日志仅保存结构化元数据与脱敏后上下文摘要，不存储任何原始敏感明文。',
    logFieldId: '日志 ID', logFieldTime: '触发时间', logFieldSubject: '脱敏主体',
    logFieldModel: '模型与协议', logFieldFlowRun: 'Flow Run ID', logFieldRestore: '还原策略',
    logFieldTotals: '总命中 / 总还原', colMatchRule: '命中规则', colMatchPlaceholder: '占位符',
    colMatchHint: '脱敏前缀 / 长度', colMatchCounts: '命中 / 还原', colMatchSnippet: '脱敏上下文摘要',
    noData: '暂无数据',
    syncSuccess: (v: number, r: number, s: number) => `策略已同步至宿主（版本 v${v}，已启用 ${r} 条规则，已绑定 ${s} 个生效主体）`,
    errorMap: {
      privacy_custom_regex_invalid: '正则表达式语法无效或超出线性引擎复杂度限制，请检查表达式。',
      privacy_custom_regex_matches_empty: '正则表达式不能匹配空字符串，请收紧匹配条件。',
      privacy_custom_regex_empty: '正则表达式不能为空。',
      privacy_custom_regex_too_long: '正则表达式超过 512 字符上限。',
      privacy_rule_limit_exceeded: '自定义正则规则数量已达到上限（128 条）。',
      privacy_allowlist_limit_exceeded: '白名单条目超过上限（256 条）。',
      builtin_rule_cannot_delete: '内置规则不支持删除，可通过开关停用。',
      privacy_rule_fields_required: '请填写完整的规则名称、占位符类型与正则表达式。',
      privacy_masking_invalid_uuid: 'Flow Run ID 需为有效的 UUID 格式。',
      default: '操作失败，请检查配置后重试。',
    } as Record<string, string>,
  },
  en: {
    title: 'Privacy Masking',
    subtitle: 'Automatically redact sensitive inputs into deterministic placeholders before upstream model calls, with bidirectional restoration on by default.',
    masterLabel: 'Workspace Masking', enabled: 'Enabled', disabled: 'Disabled', refresh: 'Refresh',
    tabRules: 'Masking Rules', tabSubjects: 'Masking Subjects', tabLogs: 'Masking Logs',
    allCategories: 'All Categories', catSecrets: 'Secrets & Credentials', catPersonal: 'Personal PII',
    catCrypto: 'Crypto Keys', catNetwork: 'Network', catCustom: 'Custom Regex',
    searchRulesPlaceholder: 'Search by rule name, placeholder kind, or regex pattern',
    addCustomRule: 'Add Custom Regex', allowlistBtn: 'Allowlist', liveTestBtn: 'Live Preview',
    colRuleName: 'Rule', colPlaceholder: 'Placeholder Kind', colSource: 'Source / Category',
    colPriority: 'Priority', colStatus: 'Enabled', colActions: 'Actions',
    tagBuiltin: 'Built-in', tagCustom: 'Custom', edit: 'Edit', delete: 'Delete',
    deleteRuleConfirm: 'Delete this custom regex rule? Any subject bindings referencing it will also be updated.',
    builtinReadOnlyHint: 'Built-in toggle',
    drawerCreateRule: 'Create Custom Regex Rule', drawerEditRule: 'Edit Custom Regex Rule',
    fieldRuleName: 'Rule Name', fieldRuleNamePlaceholder: 'e.g. Employee ID / Internal Order Secret',
    fieldPlaceholderKind: 'Placeholder Kind',
    fieldPlaceholderKindHelp: 'Uppercase letters, digits, and underscores. Produces {{KIND_<8-char-tag>}}.',
    fieldPattern: 'Regular Expression',
    fieldPatternHelp: 'Linear-time regex engine (no ReDoS); empty matches are rejected. If a capture group (...) is present, only group 1 is replaced.',
    fieldPriority: 'Priority', fieldPriorityHelp: 'Lower number runs earlier', fieldEnableNow: 'Enable immediately',
    inlineTestTitle: 'Test Pattern Before Saving', inlineTestPlaceholder: 'Paste sample text to verify this regex...',
    runDraftTest: 'Test Regex', save: 'Save & Sync', cancel: 'Cancel',
    allowlistTitle: 'Masking Allowlist',
    allowlistDesc: 'One exact exempt value per line (case-insensitive). Allowlisted values are never masked.',
    allowlistPlaceholder: 'One value per line, e.g.:\nsk-demo-public-example-1234567890\nops@public.company.com',
    liveTestTitle: 'Live Masking & Restoration Preview',
    liveTestDesc: 'Runs the host masking engine using all currently enabled workspace rules and allowlist without writing audit logs.',
    fillSample: 'Insert Sample Text', liveTestInput: 'Sample Input', liveTestRestore: 'Simulate Bidirectional Restore',
    runPreview: 'Run Preview', previewMaskedLabel: 'Masked Payload (Sent Upstream)',
    previewRestoredLabel: 'Restored Output (Returned to User)', previewHitsTitle: 'Matched Rules',
    previewNoHits: 'No enabled rules matched',
    subjectsChainNote: 'Sequential routing chain: when multiple subjects match, Agent-Flow runs first followed by Model Instance, and bidirectional restoration unwinds in LIFO order. When Restore is ON, restored content is persisted; when OFF, masked placeholders are stored.',
    subjectModelInstances: 'Model Instances', subjectAgentFlows: 'Agent-Flows',
    colSubjectName: 'Subject', colMaskingSwitch: 'Masking', colRestoreSwitch: 'Restore Output', colRuleScope: 'Rule Scope',
    restoreOnTip: 'ON: auto-restore streams & DB persistence; OFF: keep masked placeholders in DB',
    restoreOn: 'Bidirectional Restore', restoreOff: 'Masked Storage', ruleScopeAll: 'All Enabled Rules',
    ruleScopeSelected: (n: number) => `${n} Selected`, ruleScopeUnbound: 'Unbound',
    configure: 'Configure', unbind: 'Clear Binding', unbindConfirm: 'Remove this subject binding?',
    subjectDrawerTitle: 'Configure Masking Subject', fieldRuleMode: 'Rule Scope',
    fieldRuleModeAll: 'Apply all enabled rules', fieldRuleModeSelected: 'Apply selected rules only',
    fieldSelectRules: 'Select Rules', filterSubjectKind: 'Subject Kind', filterAll: 'All',
    filterPlaceholderKind: 'Placeholder Kind', filterFlowRunId: 'Flow Run ID',
    queryBtn: 'Search', resetBtn: 'Reset', loadMore: 'Load More',
    colTime: 'Time', colLogSubject: 'Subject & Model', colRestoreMode: 'Restore Mode',
    colCounts: 'Hits / Restored', colMatchedSummary: 'Matched Rules', detailBtn: 'Details',
    logDetailTitle: 'Masking Log Details',
    logZeroPlaintextNote: 'Masking logs store structured metadata and masked context snippets only — raw secrets are never persisted.',
    logFieldId: 'Log ID', logFieldTime: 'Created At', logFieldSubject: 'Subject',
    logFieldModel: 'Model & Protocol', logFieldFlowRun: 'Flow Run ID', logFieldRestore: 'Restore Policy',
    logFieldTotals: 'Total Hits / Restored', colMatchRule: 'Rule', colMatchPlaceholder: 'Placeholder',
    colMatchHint: 'Prefix Hint / Length', colMatchCounts: 'Hits / Restored', colMatchSnippet: 'Masked Context Snippet',
    noData: 'No records',
    syncSuccess: (v: number, r: number, s: number) => `Policy synced to host (v${v}, ${r} enabled rules, ${s} active subjects)`,
    errorMap: {
      privacy_custom_regex_invalid: 'Invalid regular expression syntax or exceeds linear-time complexity limits.',
      privacy_custom_regex_matches_empty: 'Regular expression must not match empty strings.',
      privacy_custom_regex_empty: 'Regular expression is required.',
      privacy_custom_regex_too_long: 'Regular expression exceeds the 512-character limit.',
      privacy_rule_limit_exceeded: 'Maximum custom rule limit reached (128).',
      privacy_allowlist_limit_exceeded: 'Allowlist exceeds maximum limit (256 items).',
      builtin_rule_cannot_delete: 'Built-in rules cannot be deleted; disable the toggle instead.',
      privacy_rule_fields_required: 'Rule name, placeholder kind, and pattern are required.',
      privacy_masking_invalid_uuid: 'Flow Run ID must be a valid UUID.',
      default: 'Operation failed. Please check your input and try again.',
    } as Record<string, string>,
  },
};

const SAMPLE_PREVIEW_TEXT =
  '调用方密钥 sk-proj-AbCdEf1234567890GhIjKlMnOpQrStUv，数据库连接 postgres://admin:Sup3rSecr3tPwd!@db.internal:5432/prod，联系人 alice.wang@acme-corp.io，手机号 13812345678（订单号 order_id=13812345678 不应误杀），银行卡 4532-0151-1283-0366。';

function formatTimestamp(raw: string): string {
  const date = new Date(raw);
  return Number.isNaN(date.getTime()) ? raw : date.toLocaleString();
}

// Keep the label and badge in one measured, non-wrapping tab label for the native ink bar.
function tabLabel(text: string, count?: number, color?: string) {
  return (
    <Flex component="span" align="center" gap={6} style={{ display: 'inline-flex', whiteSpace: 'nowrap' }}>
      <span>{text}</span>
      {count === undefined ? null : <Badge count={count} color={color} showZero />}
    </Flex>
  );
}

export default function PrivacyMaskingSettingsPage({ ctx }: { ctx?: SettingsPageContext }) {
  const isEnglish = String(ctx?.ui?.locale ?? 'zh_Hans').toLowerCase().startsWith('en');
  const t = isEnglish ? COPY.en : COPY.zh;
  const screens = Grid.useBreakpoint();
  const drawerWidth = screens.md ? 560 : '100%';

  const [activeTab, setActiveTab] = useState<'rules' | 'subjects' | 'logs'>('rules');
  const [loading, setLoading] = useState(false);
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);
  const [syncNotice, setSyncNotice] = useState<string | null>(null);

  const [workspaceEnabled, setWorkspaceEnabled] = useState(true);
  const [allowlist, setAllowlist] = useState<string[]>([]);
  const [rules, setRules] = useState<MaskingRule[]>([]);
  const [builtinCatalog, setBuiltinCatalog] = useState<BuiltinDescriptor[]>([]);

  const [ruleCategory, setRuleCategory] = useState<string>('all');
  const [ruleSearch, setRuleSearch] = useState('');
  const [ruleDrawerOpen, setRuleDrawerOpen] = useState(false);
  const [editingRule, setEditingRule] = useState<MaskingRule | null>(null);
  const [ruleForm] = Form.useForm();
  const [draftTestText, setDraftTestText] = useState('');
  const [draftTestResult, setDraftTestResult] = useState<PreviewResult | null>(null);
  const [draftTestError, setDraftTestError] = useState<string | null>(null);

  const [allowlistDrawerOpen, setAllowlistDrawerOpen] = useState(false);
  const [allowlistDraft, setAllowlistDraft] = useState('');

  const [previewDrawerOpen, setPreviewDrawerOpen] = useState(false);
  const [previewText, setPreviewText] = useState(SAMPLE_PREVIEW_TEXT);
  const [previewRestore, setPreviewRestore] = useState(true);
  const [previewResult, setPreviewResult] = useState<PreviewResult | null>(null);

  const [subjectSegment, setSubjectSegment] = useState<SubjectKind>('model_provider_instance');
  const [modelInstances, setModelInstances] = useState<ModelInstanceSubject[]>([]);
  const [agentFlows, setAgentFlows] = useState<AgentFlowSubject[]>([]);
  const [subjectsLoaded, setSubjectsLoaded] = useState(false);
  const [subjectDrawer, setSubjectDrawer] = useState<UnifiedSubjectRow | null>(null);
  const [subjectForm] = Form.useForm();

  const [logs, setLogs] = useState<LogEntry[]>([]);
  const [logsNextCursor, setLogsNextCursor] = useState<string | null>(null);
  const [logsLoaded, setLogsLoaded] = useState(false);
  const [logFilterSubjectKind, setLogFilterSubjectKind] = useState<string>('all');
  const [logFilterPlaceholder, setLogFilterPlaceholder] = useState<string>('');
  const [logFilterFlowRunId, setLogFilterFlowRunId] = useState<string>('');
  const [detailLog, setDetailLog] = useState<LogEntry | null>(null);

  const catalogByCode = useMemo(
    () => new Map(builtinCatalog.map((item) => [item.builtin_code, item])),
    [builtinCatalog]
  );

  const explainError = useCallback((err: unknown, envelope?: ApiEnvelope): string => {
    const code = envelope?.error?.code;
    if (code && t.errorMap[code]) return t.errorMap[code];
    if (code) return `${t.errorMap.default} (${code})`;
    return err instanceof Error && err.message ? err.message : t.errorMap.default;
  }, [t]);

  const applySyncNotice = useCallback((sync?: SyncReceipt) => {
    if (sync) setSyncNotice(t.syncSuccess(sync.policy_version, sync.enabled_rule_count, sync.active_subject_count));
  }, [t]);

  const callApi = useCallback(async <T extends ApiEnvelope>(
    subpath: string,
    method: 'GET' | 'POST' | 'PUT' | 'DELETE' = 'GET',
    body?: unknown
  ): Promise<T> => {
    const resp = await request<T>({ path: `${API_ROOT}/${subpath}`, method, body });
    if (!resp || !resp.success) throw new Error(explainError(null, resp));
    return resp;
  }, [explainError]);

  const loadState = useCallback(async () => {
    setLoading(true); setErrorMessage(null);
    try {
      const resp = await callApi<StateResponse>('state', 'GET');
      setWorkspaceEnabled(resp.enabled ?? true);
      setAllowlist(resp.allowlist ?? []);
      setRules(resp.rules ?? []);
      setBuiltinCatalog(resp.builtin_catalog ?? []);
    } catch (err) { setErrorMessage(explainError(err)); }
    finally { setLoading(false); }
  }, [callApi, explainError]);

  const loadSubjects = useCallback(async () => {
    setLoading(true); setErrorMessage(null);
    try {
      const resp = await callApi<SubjectsResponse>('subjects', 'GET');
      setModelInstances(resp.model_provider_instances ?? []);
      setAgentFlows(resp.agent_flows ?? []);
      setSubjectsLoaded(true);
    } catch (err) { setErrorMessage(explainError(err)); }
    finally { setLoading(false); }
  }, [callApi, explainError]);

  const loadLogs = useCallback(async (cursor?: string | null, append = false) => {
    setLoading(true); setErrorMessage(null);
    try {
      const resp = await callApi<LogsResponse>('logs/query', 'POST', {
        subject_kind: logFilterSubjectKind === 'all' ? null : logFilterSubjectKind,
        placeholder_kind: logFilterPlaceholder.trim() || null,
        flow_run_id: logFilterFlowRunId.trim() || null,
        limit: 30,
        cursor: cursor || null,
      });
      const items = resp.items ?? [];
      setLogs((prev) => (append ? [...prev, ...items] : items));
      setLogsNextCursor(resp.next_cursor ?? null);
      setLogsLoaded(true);
    } catch (err) { setErrorMessage(explainError(err)); }
    finally { setLoading(false); }
  }, [callApi, explainError, logFilterFlowRunId, logFilterPlaceholder, logFilterSubjectKind]);

  useEffect(() => { void loadState(); }, [loadState]);
  useEffect(() => {
    if (activeTab === 'subjects' && !subjectsLoaded) void loadSubjects();
    else if (activeTab === 'logs' && !logsLoaded) void loadLogs(null, false);
  }, [activeTab, loadLogs, loadSubjects, logsLoaded, subjectsLoaded]);

  const handleToggleWorkspace = async (checked: boolean) => {
    setBusyKey('workspace'); setErrorMessage(null);
    try {
      const resp = await callApi<StateResponse>('settings', 'PUT', { enabled: checked });
      setWorkspaceEnabled(resp.enabled ?? checked);
      applySyncNotice(resp.sync);
    } catch (err) { setErrorMessage(explainError(err)); }
    finally { setBusyKey(null); }
  };

  const handleToggleRule = async (rule: MaskingRule, checked: boolean) => {
    setBusyKey(`rule:${rule.rule_id}`); setErrorMessage(null);
    try {
      const resp = await callApi<StateResponse>(`rules/${encodeURIComponent(rule.rule_id)}`, 'PUT', { enabled: checked });
      if (resp.rules) setRules(resp.rules);
      applySyncNotice(resp.sync);
    } catch (err) { setErrorMessage(explainError(err)); }
    finally { setBusyKey(null); }
  };

  const openRuleDrawer = (rule: MaskingRule | null) => {
    setEditingRule(rule);
    ruleForm.setFieldsValue(rule
      ? { name: rule.name, placeholder_kind: rule.placeholder_kind, pattern: rule.pattern ?? '', priority: rule.priority, enabled: rule.enabled }
      : { name: '', placeholder_kind: '', pattern: '', priority: 200, enabled: true }
    );
    setDraftTestText(''); setDraftTestResult(null); setDraftTestError(null);
    setRuleDrawerOpen(true);
  };

  const handleRunDraftRegexTest = async () => {
    const pattern = String(ruleForm.getFieldValue('pattern') ?? '').trim();
    const placeholderKind = String(ruleForm.getFieldValue('placeholder_kind') ?? '').trim() || 'CUSTOM';
    const name = String(ruleForm.getFieldValue('name') ?? '').trim() || 'Draft Regex';
    if (!pattern || !draftTestText.trim()) return;
    setBusyKey('draft-test'); setDraftTestError(null);
    try {
      const resp = await callApi<PreviewResponse>('preview', 'POST', {
        text: draftTestText, restore_output: true,
        draft_rule: { name, placeholder_kind: placeholderKind, pattern },
      });
      setDraftTestResult({ masked_text: resp.masked_text ?? '', restored_text: resp.restored_text ?? null, hits: resp.hits ?? [], total_hits: resp.total_hits ?? 0 });
    } catch (err) { setDraftTestResult(null); setDraftTestError(explainError(err)); }
    finally { setBusyKey(null); }
  };

  const handleSaveRule = async () => {
    const values = await ruleForm.validateFields();
    setBusyKey('save-rule'); setErrorMessage(null);
    try {
      const payload = { name: values.name, placeholder_kind: values.placeholder_kind, pattern: values.pattern, priority: values.priority, enabled: values.enabled };
      const resp = editingRule
        ? await callApi<StateResponse>(`rules/${encodeURIComponent(editingRule.rule_id)}`, 'PUT', payload)
        : await callApi<StateResponse>('rules', 'POST', payload);
      if (resp.rules) setRules(resp.rules);
      applySyncNotice(resp.sync);
      setRuleDrawerOpen(false);
    } catch (err) { setErrorMessage(explainError(err)); }
    finally { setBusyKey(null); }
  };

  const handleDeleteRule = async (ruleId: string) => {
    setBusyKey(`delete:${ruleId}`); setErrorMessage(null);
    try {
      const resp = await callApi<StateResponse>(`rules/${encodeURIComponent(ruleId)}`, 'DELETE');
      if (resp.rules) setRules(resp.rules);
      applySyncNotice(resp.sync);
    } catch (err) { setErrorMessage(explainError(err)); }
    finally { setBusyKey(null); }
  };

  const handleSaveAllowlist = async () => {
    setBusyKey('allowlist'); setErrorMessage(null);
    try {
      const entries = allowlistDraft.split(/\r?\n/).map((line) => line.trim()).filter(Boolean);
      const resp = await callApi<StateResponse>('settings', 'PUT', { allowlist: entries });
      setAllowlist(resp.allowlist ?? entries);
      applySyncNotice(resp.sync);
      setAllowlistDrawerOpen(false);
    } catch (err) { setErrorMessage(explainError(err)); }
    finally { setBusyKey(null); }
  };

  const handleRunLivePreview = async () => {
    setBusyKey('preview'); setErrorMessage(null);
    try {
      const resp = await callApi<PreviewResponse>('preview', 'POST', { text: previewText, restore_output: previewRestore });
      setPreviewResult({ masked_text: resp.masked_text ?? '', restored_text: resp.restored_text ?? null, hits: resp.hits ?? [], total_hits: resp.total_hits ?? 0 });
    } catch (err) { setErrorMessage(explainError(err)); }
    finally { setBusyKey(null); }
  };

  const handleQuickSubjectUpdate = async (
    row: UnifiedSubjectRow,
    patch: { enabled?: boolean; restore_output?: boolean; rule_mode?: RuleMode; rule_ids?: string[] }
  ) => {
    setBusyKey(`subj:${row.subject_kind}:${row.subject_id}`); setErrorMessage(null);
    try {
      const resp = await callApi<ApiEnvelope>(
        `subjects/${encodeURIComponent(row.subject_kind)}/${encodeURIComponent(row.subject_id)}`,
        'PUT',
        { subject_name: row.name, ...patch }
      );
      applySyncNotice(resp.sync);
      await loadSubjects();
    } catch (err) { setErrorMessage(explainError(err)); }
    finally { setBusyKey(null); }
  };

  const openSubjectDrawer = (row: UnifiedSubjectRow) => {
    setSubjectDrawer(row);
    subjectForm.setFieldsValue({
      enabled: row.binding?.enabled ?? true,
      restore_output: row.binding?.restore_output ?? true,
      rule_mode: row.binding?.rule_mode ?? 'all_enabled',
      rule_ids: row.binding?.rule_ids ?? [],
    });
  };

  const handleSaveSubjectDrawer = async () => {
    if (!subjectDrawer) return;
    const values = await subjectForm.validateFields();
    await handleQuickSubjectUpdate(subjectDrawer, {
      enabled: values.enabled,
      restore_output: values.restore_output,
      rule_mode: values.rule_mode,
      rule_ids: values.rule_mode === 'selected_rules' ? values.rule_ids ?? [] : [],
    });
    setSubjectDrawer(null);
  };

  const handleDeleteSubjectBinding = async (row: UnifiedSubjectRow) => {
    setBusyKey(`subj-del:${row.subject_kind}:${row.subject_id}`); setErrorMessage(null);
    try {
      const resp = await callApi<ApiEnvelope>(
        `subjects/${encodeURIComponent(row.subject_kind)}/${encodeURIComponent(row.subject_id)}`,
        'DELETE'
      );
      applySyncNotice(resp.sync);
      setSubjectDrawer(null);
      await loadSubjects();
    } catch (err) { setErrorMessage(explainError(err)); }
    finally { setBusyKey(null); }
  };

  const ruleCategoryLabel = useCallback((rule: MaskingRule): string => {
    if (rule.kind === 'custom_regex') return t.catCustom;
    const cat = rule.builtin_code ? catalogByCode.get(rule.builtin_code)?.category : undefined;
    if (cat === 'secrets') return t.catSecrets;
    if (cat === 'personal') return t.catPersonal;
    if (cat === 'crypto') return t.catCrypto;
    if (cat === 'network') return t.catNetwork;
    return t.tagBuiltin;
  }, [catalogByCode, t]);

  const ruleDisplayTitle = useCallback((rule: MaskingRule): string => {
    if (rule.kind === 'builtin' && rule.builtin_code) {
      const desc = catalogByCode.get(rule.builtin_code);
      if (desc) return isEnglish ? desc.display_name_en : desc.display_name_zh;
    }
    return rule.name;
  }, [catalogByCode, isEnglish]);

  const ruleDescription = useCallback((rule: MaskingRule): string => {
    if (rule.kind === 'builtin' && rule.builtin_code) {
      const desc = catalogByCode.get(rule.builtin_code);
      if (desc) return isEnglish ? desc.description_en : desc.description_zh;
    }
    return rule.pattern ?? '';
  }, [catalogByCode, isEnglish]);

  const filteredRules = useMemo(() => {
    const q = ruleSearch.trim().toLowerCase();
    return rules.filter((rule) => {
      if (ruleCategory !== 'all') {
        if (ruleCategory === 'custom_regex' && rule.kind !== 'custom_regex') return false;
        if (ruleCategory !== 'custom_regex') {
          const cat = rule.builtin_code ? catalogByCode.get(rule.builtin_code)?.category : null;
          if (cat !== ruleCategory) return false;
        }
      }
      if (!q) return true;
      return ruleDisplayTitle(rule).toLowerCase().includes(q)
        || rule.placeholder_kind.toLowerCase().includes(q)
        || (rule.pattern ?? '').toLowerCase().includes(q)
        || rule.rule_id.toLowerCase().includes(q);
    });
  }, [catalogByCode, ruleCategory, ruleDisplayTitle, ruleSearch, rules]);

  const activeModelCount = useMemo(() => modelInstances.filter((m) => m.binding?.enabled).length, [modelInstances]);
  const activeFlowCount = useMemo(() => agentFlows.filter((f) => f.binding?.enabled).length, [agentFlows]);

  const subjectRows = useMemo<UnifiedSubjectRow[]>(() => {
    if (subjectSegment === 'model_provider_instance') {
      return modelInstances.map((m) => {
        const badges: UnifiedSubjectRow['badges'] = [{ kind: 'provider', label: m.provider_code }];
        if (m.protocol.toLowerCase() !== m.provider_code.toLowerCase()) {
          badges.push({ kind: 'protocol', label: m.protocol, color: 'default' });
        }
        return {
          subject_kind: 'model_provider_instance',
          subject_id: m.instance_id,
          name: m.display_name,
          badges,
          binding: m.binding,
        };
      });
    }
    return agentFlows.map((f) => ({
      subject_kind: 'agent_flow',
      subject_id: f.application_id,
      name: f.name,
      badges: [{ kind: 'status', label: f.status, color: f.status === 'published' ? 'green' : 'default' }],
      binding: f.binding,
    }));
  }, [agentFlows, modelInstances, subjectSegment]);

  const watchRuleMode = Form.useWatch('rule_mode', subjectForm);

  return (
    <section data-testid="privacy-masking-settings" style={{ width: '100%' }}>
      <Flex justify="space-between" align={screens.md ? 'center' : 'flex-start'} vertical={!screens.md} gap={12} style={{ marginBottom: 16 }}>
        <div>
          <Typography.Title level={4} style={{ margin: 0 }}>{t.title}</Typography.Title>
          <Typography.Text type="secondary">{t.subtitle}</Typography.Text>
        </div>
        <Space wrap>
          <Space size={8}>
            <Typography.Text strong>{t.masterLabel}</Typography.Text>
            <Switch
              data-testid="privacy-workspace-switch"
              checked={workspaceEnabled}
              loading={busyKey === 'workspace'}
              onChange={(checked) => void handleToggleWorkspace(checked)}
              checkedChildren={t.enabled}
              unCheckedChildren={t.disabled}
            />
          </Space>
          <Button
            loading={loading}
            onClick={() => {
              void loadState();
              if (activeTab === 'subjects') void loadSubjects();
              if (activeTab === 'logs') void loadLogs(null, false);
            }}
          >
            {t.refresh}
          </Button>
        </Space>
      </Flex>

      {errorMessage ? (
        <Alert type="error" showIcon closable onClose={() => setErrorMessage(null)} title={errorMessage} style={{ marginBottom: 12 }} />
      ) : null}
      {syncNotice ? (
        <Alert type="success" showIcon closable onClose={() => setSyncNotice(null)} title={syncNotice} style={{ marginBottom: 12 }} />
      ) : null}

      <Tabs
        activeKey={activeTab}
        onChange={(key) => setActiveTab(key as 'rules' | 'subjects' | 'logs')}
        items={[
          {
            key: 'rules',
            label: tabLabel(t.tabRules, rules.filter((r) => r.enabled).length, "#1677ff"),
            children: (
              <div data-testid="privacy-tab-rules">
                <Flex justify="space-between" align={screens.md ? 'center' : 'stretch'} vertical={!screens.md} gap={12} style={{ marginBottom: 16 }}>
                  <Space wrap>
                    <Select
                      value={ruleCategory}
                      onChange={setRuleCategory}
                      style={{ width: screens.md ? 160 : '100%' }}
                      options={[
                        { value: 'all', label: t.allCategories },
                        { value: 'secrets', label: t.catSecrets },
                        { value: 'personal', label: t.catPersonal },
                        { value: 'crypto', label: t.catCrypto },
                        { value: 'network', label: t.catNetwork },
                        { value: 'custom_regex', label: t.catCustom },
                      ]}
                    />
                    <Input.Search allowClear value={ruleSearch} onChange={(e) => setRuleSearch(e.target.value)} placeholder={t.searchRulesPlaceholder} style={{ width: screens.md ? 280 : '100%' }} />
                  </Space>
                  <Space wrap>
                    <Button onClick={() => { setAllowlistDraft(allowlist.join('\n')); setAllowlistDrawerOpen(true); }}>
                      {t.allowlistBtn} ({allowlist.length})
                    </Button>
                    <Button data-testid="privacy-open-preview-btn" onClick={() => { setPreviewResult(null); setPreviewDrawerOpen(true); }}>
                      {t.liveTestBtn}
                    </Button>
                    <Button type="primary" data-testid="privacy-add-rule-btn" onClick={() => openRuleDrawer(null)}>
                      {t.addCustomRule}
                    </Button>
                  </Space>
                </Flex>

                <Table<MaskingRule>
                  rowKey="rule_id"
                  size="middle"
                  loading={loading}
                  dataSource={filteredRules}
                  pagination={false}
                  scroll={{ x: 'max-content' }}
                  locale={{ emptyText: <Empty description={t.noData} /> }}
                  columns={[
                    {
                      title: t.colRuleName,
                      key: 'name',
                      render: (_, record) => (
                        <div style={{ maxWidth: 460 }}>
                          <Space size={6} wrap>
                            <Typography.Text strong>{ruleDisplayTitle(record)}</Typography.Text>
                            <Tag color={record.kind === 'builtin' ? 'blue' : 'purple'}>
                              {record.kind === 'builtin' ? t.tagBuiltin : t.tagCustom}
                            </Tag>
                          </Space>
                          <div>
                            <Typography.Text type="secondary" style={{ fontSize: 12, fontFamily: record.kind === 'custom_regex' ? 'monospace' : undefined, wordBreak: 'break-all' }}>
                              {ruleDescription(record)}
                            </Typography.Text>
                          </div>
                        </div>
                      ),
                    },
                    {
                      title: t.colPlaceholder,
                      dataIndex: 'placeholder_kind',
                      width: 180,
                      render: (kind: string) => <Typography.Text code>{`{{${kind}_…}}`}</Typography.Text>,
                    },
                    { title: t.colSource, key: 'category', width: 140, render: (_, record) => <Tag>{ruleCategoryLabel(record)}</Tag> },
                    { title: t.colPriority, dataIndex: 'priority', width: 90, align: 'right' },
                    {
                      title: t.colStatus,
                      key: 'enabled',
                      width: 90,
                      render: (_, record) => (
                        <Switch size="small" checked={record.enabled} loading={busyKey === `rule:${record.rule_id}`} onChange={(checked) => void handleToggleRule(record, checked)} />
                      ),
                    },
                    {
                      title: t.colActions,
                      key: 'actions',
                      width: 140,
                      render: (_, record) =>
                        record.kind === 'custom_regex' ? (
                          <Space size={8}>
                            <Button type="link" size="small" style={{ padding: 0 }} onClick={() => openRuleDrawer(record)}>{t.edit}</Button>
                            <Popconfirm title={t.deleteRuleConfirm} onConfirm={() => void handleDeleteRule(record.rule_id)}>
                              <Button type="link" size="small" danger style={{ padding: 0 }} loading={busyKey === `delete:${record.rule_id}`}>{t.delete}</Button>
                            </Popconfirm>
                          </Space>
                        ) : (
                          <Typography.Text type="secondary" style={{ fontSize: 12 }}>{t.builtinReadOnlyHint}</Typography.Text>
                        ),
                    },
                  ]}
                />
              </div>
            ),
          },
          {
            key: 'subjects',
            label: tabLabel(t.tabSubjects, activeModelCount + activeFlowCount, "#52c41a"),
            children: (
              <div data-testid="privacy-tab-subjects">
                <Alert type="info" showIcon title={t.subjectsChainNote} style={{ marginBottom: 16 }} />
                <Flex justify="space-between" align="center" wrap="wrap" gap={12} style={{ marginBottom: 16 }}>
                  <Segmented
                    value={subjectSegment}
                    onChange={(val) => setSubjectSegment(val as SubjectKind)}
                    options={[
                      { value: 'model_provider_instance', label: `${t.subjectModelInstances} (${activeModelCount}/${modelInstances.length})` },
                      { value: 'agent_flow', label: `${t.subjectAgentFlows} (${activeFlowCount}/${agentFlows.length})` },
                    ]}
                  />
                </Flex>

                <Table<UnifiedSubjectRow>
                  rowKey={(rec) => `${rec.subject_kind}:${rec.subject_id}`}
                  size="middle"
                  loading={loading}
                  dataSource={subjectRows}
                  pagination={false}
                  scroll={{ x: 'max-content' }}
                  locale={{ emptyText: <Empty description={t.noData} /> }}
                  columns={[
                    {
                      title: t.colSubjectName,
                      key: 'name',
                      render: (_, rec) => (
                        <div>
                          <Space size={6} wrap>
                            <Typography.Text strong>{rec.name}</Typography.Text>
                            {rec.badges.map((b) => <Tag key={b.kind} color={b.color}>{b.label}</Tag>)}
                          </Space>
                          <div><Typography.Text type="secondary" style={{ fontSize: 12 }}>{rec.subject_id}</Typography.Text></div>
                        </div>
                      ),
                    },
                    {
                      title: t.colMaskingSwitch,
                      key: 'enabled',
                      width: 110,
                      render: (_, rec) => (
                        <Switch
                          size="small"
                          checked={Boolean(rec.binding?.enabled)}
                          loading={busyKey === `subj:${rec.subject_kind}:${rec.subject_id}`}
                          onChange={(checked) => void handleQuickSubjectUpdate(rec, { enabled: checked, restore_output: rec.binding?.restore_output ?? true })}
                        />
                      ),
                    },
                    {
                      title: <Tooltip title={t.restoreOnTip}><span>{t.colRestoreSwitch}</span></Tooltip>,
                      key: 'restore_output',
                      width: 160,
                      render: (_, rec) => {
                        const restoreOn = rec.binding ? rec.binding.restore_output : true;
                        return (
                          <Space size={6}>
                            <Switch
                              size="small"
                              disabled={!rec.binding}
                              checked={restoreOn}
                              loading={busyKey === `subj:${rec.subject_kind}:${rec.subject_id}`}
                              onChange={(checked) => void handleQuickSubjectUpdate(rec, { restore_output: checked })}
                            />
                            <Tag color={restoreOn ? 'green' : 'orange'}>{restoreOn ? t.restoreOn : t.restoreOff}</Tag>
                          </Space>
                        );
                      },
                    },
                    {
                      title: t.colRuleScope,
                      key: 'rule_mode',
                      width: 160,
                      render: (_, rec) => {
                        if (!rec.binding) return <Typography.Text type="secondary">{t.ruleScopeUnbound}</Typography.Text>;
                        return rec.binding.rule_mode === 'selected_rules'
                          ? <Tag color="purple">{t.ruleScopeSelected(rec.binding.rule_ids.length)}</Tag>
                          : <Tag color="blue">{t.ruleScopeAll}</Tag>;
                      },
                    },
                    {
                      title: t.colActions,
                      key: 'actions',
                      width: 110,
                      render: (_, rec) => (
                        <Button type="link" size="small" style={{ padding: 0 }} onClick={() => openSubjectDrawer(rec)}>{t.configure}</Button>
                      ),
                    },
                  ]}
                />
              </div>
            ),
          },
          {
            key: 'logs',
            label: tabLabel(t.tabLogs),
            children: (
              <div data-testid="privacy-tab-logs">
                <Space wrap style={{ marginBottom: 16 }}>
                  <Select
                    value={logFilterSubjectKind}
                    onChange={setLogFilterSubjectKind}
                    style={{ width: 170 }}
                    options={[
                      { value: 'all', label: `${t.filterSubjectKind}: ${t.filterAll}` },
                      { value: 'model_provider_instance', label: t.subjectModelInstances },
                      { value: 'agent_flow', label: t.subjectAgentFlows },
                    ]}
                  />
                  <Input allowClear value={logFilterPlaceholder} onChange={(e) => setLogFilterPlaceholder(e.target.value)} placeholder={t.filterPlaceholderKind} style={{ width: 170 }} />
                  <Input allowClear value={logFilterFlowRunId} onChange={(e) => setLogFilterFlowRunId(e.target.value)} placeholder={t.filterFlowRunId} style={{ width: 240 }} />
                  <Button type="primary" loading={loading} onClick={() => void loadLogs(null, false)}>{t.queryBtn}</Button>
                  <Button onClick={() => { setLogFilterSubjectKind('all'); setLogFilterPlaceholder(''); setLogFilterFlowRunId(''); setLogsLoaded(false); }}>{t.resetBtn}</Button>
                </Space>

                <Table<LogEntry>
                  rowKey="log_id"
                  size="middle"
                  loading={loading}
                  dataSource={logs}
                  pagination={false}
                  scroll={{ x: 'max-content' }}
                  locale={{ emptyText: <Empty description={t.noData} /> }}
                  columns={[
                    { title: t.colTime, dataIndex: 'created_at', width: 180, render: (v: string) => formatTimestamp(v) },
                    {
                      title: t.colLogSubject,
                      key: 'subject',
                      render: (_, rec) => (
                        <div>
                          <Space size={6} wrap>
                            <Tag color={rec.subject_kind === 'agent_flow' ? 'geekblue' : 'cyan'}>
                              {rec.subject_kind === 'agent_flow' ? t.subjectAgentFlows : t.subjectModelInstances}
                            </Tag>
                            <Typography.Text strong>{rec.subject_name}</Typography.Text>
                          </Space>
                          <div><Typography.Text type="secondary" style={{ fontSize: 12 }}>{rec.model_id} · {rec.protocol}</Typography.Text></div>
                        </div>
                      ),
                    },
                    {
                      title: t.colRestoreMode,
                      dataIndex: 'restore_enabled',
                      width: 120,
                      render: (enabled: boolean) => <Tag color={enabled ? 'green' : 'orange'}>{enabled ? t.restoreOn : t.restoreOff}</Tag>,
                    },
                    { title: t.colCounts, key: 'counts', width: 110, render: (_, rec) => <Typography.Text>{rec.hit_count} / {rec.restored_count}</Typography.Text> },
                    {
                      title: t.colMatchedSummary,
                      key: 'matched_rules',
                      render: (_, rec) => rec.matched_rules.length === 0 ? '-' : (
                        <Space size={4} wrap>
                          {rec.matched_rules.slice(0, 4).map((m) => <Tag key={`${m.rule_id}:${m.placeholder}`}>{m.placeholder_kind}</Tag>)}
                          {rec.matched_rules.length > 4 ? <Tag>+{rec.matched_rules.length - 4}</Tag> : null}
                        </Space>
                      ),
                    },
                    {
                      title: t.colActions,
                      key: 'actions',
                      width: 90,
                      render: (_, rec) => <Button type="link" size="small" style={{ padding: 0 }} onClick={() => setDetailLog(rec)}>{t.detailBtn}</Button>,
                    },
                  ]}
                />

                {logsNextCursor ? (
                  <Flex justify="center" style={{ marginTop: 16 }}>
                    <Button loading={loading} onClick={() => void loadLogs(logsNextCursor, true)}>{t.loadMore}</Button>
                  </Flex>
                ) : null}
              </div>
            ),
          },
        ]}
      />

      <Drawer
        title={editingRule ? t.drawerEditRule : t.drawerCreateRule}
        open={ruleDrawerOpen}
        onClose={() => setRuleDrawerOpen(false)}
        size={drawerWidth}
        destroyOnHidden
        extra={
          <Space>
            <Button onClick={() => setRuleDrawerOpen(false)}>{t.cancel}</Button>
            <Button type="primary" data-testid="privacy-save-rule-btn" loading={busyKey === 'save-rule'} onClick={() => void handleSaveRule()}>{t.save}</Button>
          </Space>
        }
      >
        <Form form={ruleForm} layout="vertical">
          <Form.Item name="name" label={t.fieldRuleName} rules={[{ required: true, whitespace: true }]}><Input placeholder={t.fieldRuleNamePlaceholder} /></Form.Item>
          <Form.Item name="placeholder_kind" label={t.fieldPlaceholderKind} extra={t.fieldPlaceholderKindHelp} rules={[{ required: true, whitespace: true }]}><Input placeholder="EMP_ID" /></Form.Item>
          <Form.Item name="pattern" label={t.fieldPattern} extra={t.fieldPatternHelp} rules={[{ required: true, whitespace: true }]}><Input.TextArea rows={3} style={{ fontFamily: 'monospace' }} placeholder="EMP-\d{6}" /></Form.Item>
          <Flex gap={16} wrap="wrap">
            <Form.Item name="priority" label={t.fieldPriority} extra={t.fieldPriorityHelp} style={{ width: 180 }}><InputNumber min={1} max={9999} style={{ width: '100%' }} /></Form.Item>
            <Form.Item name="enabled" label={t.fieldEnableNow} valuePropName="checked"><Switch /></Form.Item>
          </Flex>
        </Form>
        <Divider titlePlacement="start">{t.inlineTestTitle}</Divider>
        <Space orientation="vertical" style={{ width: '100%' }} size={10}>
          <Input.TextArea rows={3} value={draftTestText} onChange={(e) => setDraftTestText(e.target.value)} placeholder={t.inlineTestPlaceholder} />
          <Button loading={busyKey === 'draft-test'} onClick={() => void handleRunDraftRegexTest()}>{t.runDraftTest}</Button>
          {draftTestError ? <Alert type="error" showIcon title={draftTestError} /> : null}
          {draftTestResult ? (
            <div>
              <Typography.Text type="secondary">{t.previewMaskedLabel}</Typography.Text>
              <Typography.Paragraph code style={{ whiteSpace: 'pre-wrap', marginTop: 4, display: 'block', padding: 8 }}>{draftTestResult.masked_text}</Typography.Paragraph>
            </div>
          ) : null}
        </Space>
      </Drawer>

      <Drawer
        title={t.allowlistTitle}
        open={allowlistDrawerOpen}
        onClose={() => setAllowlistDrawerOpen(false)}
        size={drawerWidth}
        extra={
          <Space>
            <Button onClick={() => setAllowlistDrawerOpen(false)}>{t.cancel}</Button>
            <Button type="primary" loading={busyKey === 'allowlist'} onClick={() => void handleSaveAllowlist()}>{t.save}</Button>
          </Space>
        }
      >
        <Typography.Paragraph type="secondary">{t.allowlistDesc}</Typography.Paragraph>
        <Input.TextArea rows={10} value={allowlistDraft} onChange={(e) => setAllowlistDraft(e.target.value)} placeholder={t.allowlistPlaceholder} style={{ fontFamily: 'monospace' }} />
      </Drawer>

      <Drawer title={t.liveTestTitle} open={previewDrawerOpen} onClose={() => setPreviewDrawerOpen(false)} size={screens.md ? 640 : '100%'}>
        <Typography.Paragraph type="secondary">{t.liveTestDesc}</Typography.Paragraph>
        <Space orientation="vertical" style={{ width: '100%' }} size={12}>
          <Flex justify="space-between" align="center" wrap="wrap" gap={8}>
            <Typography.Text strong>{t.liveTestInput}</Typography.Text>
            <Button size="small" onClick={() => setPreviewText(SAMPLE_PREVIEW_TEXT)}>{t.fillSample}</Button>
          </Flex>
          <Input.TextArea data-testid="privacy-preview-input" rows={4} value={previewText} onChange={(e) => setPreviewText(e.target.value)} />
          <Flex justify="space-between" align="center" wrap="wrap" gap={8}>
            <Space><Switch checked={previewRestore} onChange={setPreviewRestore} /><Typography.Text>{t.liveTestRestore}</Typography.Text></Space>
            <Button type="primary" data-testid="privacy-run-preview-btn" loading={busyKey === 'preview'} onClick={() => void handleRunLivePreview()}>{t.runPreview}</Button>
          </Flex>
          {previewResult ? (
            <div data-testid="privacy-preview-output">
              <Divider titlePlacement="start">{t.previewMaskedLabel}</Divider>
              <Typography.Paragraph code style={{ whiteSpace: 'pre-wrap', display: 'block', padding: 10 }}>{previewResult.masked_text}</Typography.Paragraph>
              {previewResult.restored_text != null ? (
                <>
                  <Divider titlePlacement="start">{t.previewRestoredLabel}</Divider>
                  <Typography.Paragraph style={{ whiteSpace: 'pre-wrap', padding: 10, border: '1px solid #d9d9d9', borderRadius: 6 }}>{previewResult.restored_text}</Typography.Paragraph>
                </>
              ) : null}
              <Divider titlePlacement="start">{t.previewHitsTitle} ({previewResult.total_hits})</Divider>
              {previewResult.hits.length === 0 ? (
                <Typography.Text type="secondary">{t.previewNoHits}</Typography.Text>
              ) : (
                <Table<PreviewHit>
                  rowKey="placeholder"
                  size="small"
                  pagination={false}
                  dataSource={previewResult.hits}
                  columns={[
                    { title: t.colMatchRule, dataIndex: 'rule_name' },
                    { title: t.colMatchPlaceholder, dataIndex: 'placeholder', render: (v: string) => <Typography.Text code>{v}</Typography.Text> },
                    { title: t.colMatchHint, key: 'hint', render: (_, h) => <Typography.Text type="secondary">{h.prefix_hint || '—'} ({h.original_len})</Typography.Text> },
                    { title: t.colCounts, dataIndex: 'hit_count', width: 80 },
                  ]}
                />
              )}
            </div>
          ) : null}
        </Space>
      </Drawer>

      <Drawer
        title={subjectDrawer ? `${t.subjectDrawerTitle}: ${subjectDrawer.name}` : t.subjectDrawerTitle}
        open={Boolean(subjectDrawer)}
        onClose={() => setSubjectDrawer(null)}
        size={drawerWidth}
        destroyOnHidden
        extra={
          <Space>
            {subjectDrawer?.binding ? (
              <Popconfirm title={t.unbindConfirm} onConfirm={() => subjectDrawer && void handleDeleteSubjectBinding(subjectDrawer)}>
                <Button danger>{t.unbind}</Button>
              </Popconfirm>
            ) : null}
            <Button type="primary" loading={Boolean(busyKey?.startsWith('subj:'))} onClick={() => void handleSaveSubjectDrawer()}>{t.save}</Button>
          </Space>
        }
      >
        <Form form={subjectForm} layout="vertical">
          <Form.Item name="enabled" label={t.colMaskingSwitch} valuePropName="checked"><Switch /></Form.Item>
          <Form.Item name="restore_output" label={t.colRestoreSwitch} extra={t.restoreOnTip} valuePropName="checked"><Switch /></Form.Item>
          <Form.Item name="rule_mode" label={t.fieldRuleMode}>
            <Radio.Group>
              <Space orientation="vertical">
                <Radio value="all_enabled">{t.fieldRuleModeAll}</Radio>
                <Radio value="selected_rules">{t.fieldRuleModeSelected}</Radio>
              </Space>
            </Radio.Group>
          </Form.Item>
          {watchRuleMode === 'selected_rules' ? (
            <Form.Item name="rule_ids" label={t.fieldSelectRules}>
              <Checkbox.Group style={{ width: '100%' }}>
                <Space orientation="vertical" style={{ width: '100%' }}>
                  {rules.filter((r) => r.enabled).map((r) => (
                    <Checkbox key={r.rule_id} value={r.rule_id}>
                      <Space size={6}><span>{ruleDisplayTitle(r)}</span><Typography.Text code>{r.placeholder_kind}</Typography.Text></Space>
                    </Checkbox>
                  ))}
                </Space>
              </Checkbox.Group>
            </Form.Item>
          ) : null}
        </Form>
      </Drawer>

      <Drawer title={t.logDetailTitle} open={Boolean(detailLog)} onClose={() => setDetailLog(null)} size={screens.md ? 680 : '100%'}>
        {detailLog ? (
          <Space orientation="vertical" style={{ width: '100%' }} size={16}>
            <Alert type="info" showIcon title={t.logZeroPlaintextNote} />
            <Descriptions bordered size="small" column={1}>
              <Descriptions.Item label={t.logFieldId}>{detailLog.log_id}</Descriptions.Item>
              <Descriptions.Item label={t.logFieldTime}>{formatTimestamp(detailLog.created_at)}</Descriptions.Item>
              <Descriptions.Item label={t.logFieldSubject}>
                <Space>
                  <Tag>{detailLog.subject_kind === 'agent_flow' ? t.subjectAgentFlows : t.subjectModelInstances}</Tag>
                  <span>{detailLog.subject_name}</span>
                  <Typography.Text type="secondary">({detailLog.subject_id})</Typography.Text>
                </Space>
              </Descriptions.Item>
              <Descriptions.Item label={t.logFieldModel}>{detailLog.model_id} · {detailLog.protocol}</Descriptions.Item>
              <Descriptions.Item label={t.logFieldFlowRun}>{detailLog.flow_run_id || '—'}</Descriptions.Item>
              <Descriptions.Item label={t.logFieldRestore}><Tag color={detailLog.restore_enabled ? 'green' : 'orange'}>{detailLog.restore_enabled ? t.restoreOn : t.restoreOff}</Tag></Descriptions.Item>
              <Descriptions.Item label={t.logFieldTotals}>{detailLog.hit_count} / {detailLog.restored_count}</Descriptions.Item>
            </Descriptions>
            <Table<LogMatch>
              rowKey="placeholder"
              size="small"
              pagination={false}
              scroll={{ x: 'max-content' }}
              dataSource={detailLog.matched_rules}
              columns={[
                { title: t.colMatchRule, dataIndex: 'rule_name', width: 150 },
                { title: t.colMatchPlaceholder, dataIndex: 'placeholder', width: 170, render: (v: string) => <Typography.Text code>{v}</Typography.Text> },
                { title: t.colMatchHint, key: 'hint', width: 110, render: (_, m) => <Typography.Text type="secondary">{m.prefix_hint || '—'} ({m.original_len})</Typography.Text> },
                { title: t.colMatchCounts, key: 'counts', width: 90, render: (_, m) => `${m.hit_count} / ${m.restored_count}` },
                { title: t.colMatchSnippet, dataIndex: 'masked_snippet', render: (s: string) => <Typography.Text code style={{ wordBreak: 'break-all' }}>{s}</Typography.Text> },
              ]}
            />
          </Space>
        ) : null}
      </Drawer>
    </section>
  );
}
