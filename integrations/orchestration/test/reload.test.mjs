import assert from 'node:assert/strict';
import test from 'node:test';
import { copyFile, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { requestAgentMessage } from '../ipc.mjs';
import { createAgentSession, createEventBus, DefaultResourceLoader, SessionManager, SettingsManager } from '@earendil-works/pi-coding-agent';
const here=path.dirname(fileURLToPath(import.meta.url));
const clientModule=version=>`import {readFile,writeFile} from 'node:fs/promises';
export { CoreRpc, workflowSelectionError } from ${JSON.stringify(new URL('../client.mjs', import.meta.url).href)};
const label=new URL('./label.json',import.meta.url);
const viewLabels=new URL('./view-labels.json',import.meta.url);
const readViewLabels=async()=>JSON.parse(await readFile(viewLabels,'utf8').catch(()=>'{}'));
export function importFresh(url){return import(url)}
export function ownsTerminal(terminal,pid){return terminal.pid===pid}
export class AppClient {
 close(){}
 async terminal(){return {pid:process.pid,labels:{...await readViewLabels(),'herdr.pi':await readFile(label,'utf8').catch(()=>'{}')}}}
 async labels(value){await writeFile(viewLabels,JSON.stringify({...await readViewLabels(),...value}))}
 async owner(){const failure=await readFile(new URL('./owner-failure',import.meta.url),'utf8').catch(()=>undefined);if(failure!==undefined)throw new Error(failure);return this.terminal()}
 async context(){return {pid:process.pid,session:'s',terminal:'m/t1',machine:'m',space:'m/sp1'}}
 async publish(value){await writeFile(label,JSON.stringify(value))}
 async command(name,args){return {version:${JSON.stringify(version)},name,args}}
 async tracked(name,toolCallId,run){let result;try{result=await run()}catch(error){throw Object.assign(new Error(error.message),{code:'HERDR_OUTCOME_UNKNOWN',effect:'unknown'})}return {id:'tracked-1',revision:'revision-1',result,toolCallId}}
 async recoveryList(){return [{id:'tracked-1',revision:'revision-1',state:'result'}]}
 async recoveryAck(input){return {items:input.items}}
 async replicate(args){return {replicated:args}}
 async workflowSnapshot(profile){if(profile!=='fixture') throw new Error('Unknown workflow profile '+profile+'.');return {id:profile,model:'p/m'}}
 async launch({depth}){return {terminal:'m/t'+depth,tab:'m/tb'+depth,space:'m/sp'+depth}}
 async inspect(){return {state:'live',startup:'started',pid:42,session:'child'}}
}
`;
test('real Pi reload refreshes module code and never reopens the startup fallback boundary',{timeout:30000},async()=>{
 const root=await mkdtemp(path.join(tmpdir(),'herdr-orchestration-reload-'));
 const prior=new Map(['HC_TERMINAL_ID','HC_TERMINAL_SOCKET','PI_CODING_AGENT_DIR'].map(key=>[key,process.env[key]]));
 let session;
 try {
  for(const file of ['index.ts','orchestration.mjs','ipc.mjs', 'pi-watchdog.mjs','inspect.mjs','pending.mjs','sleep-hold.mjs','workflow-prompt.mjs','interrupted-turn.mjs','pane-handoff.mjs','pane-switch-causes.mjs','pane-switch-request.mjs','pi-capability-probe.mjs','pane-input-fence.mjs','recovery-record.mjs']) await copyFile(path.join(here,'..',file),path.join(root,file));
  await writeFile(path.join(root,'client.mjs'),clientModule('first'));
  process.env.HC_TERMINAL_ID='fixture';process.env.HC_TERMINAL_SOCKET='fixture';process.env.PI_CODING_AGENT_DIR=root;
  const bus=createEventBus(),settings=SettingsManager.inMemory();
  const loader=new DefaultResourceLoader({cwd:root,agentDir:root,settingsManager:settings,eventBus:bus,additionalExtensionPaths:[path.join(root,'index.ts')],noSkills:true,noPromptTemplates:true,noThemes:true,noContextFiles:true});
  await loader.reload();
  ({session}=await createAgentSession({cwd:root,agentDir:root,resourceLoader:loader,settingsManager:settings,sessionManager:SessionManager.inMemory()}));
  await session.bindExtensions({mode:'tui',onError:error=>{throw error}});
  const bridge = () => { let api; bus.emit('herdr:bridge', { provide: value => { api = value; } }); assert.ok(api); return api; };
  assert.equal(bridge().version, 1);
  assert.equal((await bridge().origin()).terminal, 'm/t1');
  assert.equal((await bridge().command('agent.history', { terminal: 'm/t2' })).version, 'first');
  assert.equal((await bridge().command('agent.remove', { terminal: 'm/t2' })).name, 'agent.remove');
  // The parked-helper commands are part of the bridge.
  for (const name of ['agent.park', 'agent.restore', 'agent.parked', 'agent.parked.forget']) {
    assert.equal((await bridge().command(name, { id: 'pk-1' })).name, name);
  }
  const tracked = await bridge().commandTracked('agent.inspect', { terminal: 'm/t2' }, { toolCallId: 'tool-1' });
  assert.deepEqual(tracked, { id: 'tracked-1', revision: 'revision-1', toolCallId: 'tool-1', result: { version: 'first', name: 'agent.inspect', args: { terminal: 'm/t2' } } });
  assert.deepEqual(await bridge().recovery.list(), [{ id: 'tracked-1', revision: 'revision-1', state: 'result' }]);
  assert.deepEqual(await bridge().recovery.ack({ items: [{ id: tracked.id, revision: tracked.revision }] }), { items: [{ id: tracked.id, revision: tracked.revision }] });
  // A replica launch goes through the client's own validation, not a raw tab.new, one level deeper than its caller.
  assert.deepEqual(await bridge().command('agent.replicate', { name: 'r', depth: 9 }), { replicated: { name: 'r', depth: 1 } });
  assert.equal((await bridge().command('workflow.get', {})).name, 'workflow.get');
  assert.equal((await bridge().command('machine.list', {})).name, 'machine.list');
  // A sub-agent is a workflow-profile launch: a profile the App does not have starts nothing.
  await assert.rejects(bridge().command('agent.subagent', { requestId: 'sub-1', name: 'research', folder: root, profile: 'missing', task: 'Look it up.' }),
    /^Error: agent\.subagent refused: Unknown workflow profile missing\./);
  await assert.rejects(bridge().command('agent.subagent', { name: 'research' }), /agent\.subagent needs a non-empty requestId/);
  await assert.rejects(bridge().command('agent.subagent', { requestId: 'sub-1', name: 'research', folder: root, profile: 'fixture', task: 'Look it up.', askUser: 'no' }), /agent\.subagent needs askUser to be true or false/);
  for (const name of ['agent.stop', 'space.new', 'tab.new']) assert.throws(() => bridge().command(name, {}));
  // Local refusals happen before a tracked request is recorded, so they keep their reason instead of an unknown outcome.
  assert.throws(() => bridge().commandTracked('tab.new', {}, { toolCallId: 'tool-2' }), error => error.message === 'Unsupported Herdr bridge command' && error.code === undefined);
  for (const depth of [3, 10]) {
    session.extensionRunner.setFlagValue('herdr-depth', String(depth));
    const replica = await bridge().commandTracked('agent.replicate', { name: 'r' }, { toolCallId: `replicate-${depth}` });
    assert.deepEqual(replica.result, { replicated: { name: 'r', depth: depth + 1 } });
    const child = await bridge().commandTracked('agent.subagent', {
      requestId: `sub-${depth}`, name: 'deep', folder: root, profile: 'fixture', task: 'Look it up.',
    }, { toolCallId: `subagent-${depth}` });
    assert.equal(child.result.outcome, 'started');
    assert.equal(child.result.terminal, `m/t${depth + 1}`);
  }
  session.extensionRunner.setFlagValue('herdr-depth', '0');
  const label=async()=>JSON.parse(await readFile(path.join(root,'label.json'),'utf8'));
  assert.equal((await label()).startup,'pending');
  const snapshot = async () => {
    const route = await label();
    return requestAgentMessage(route, { action: 'inspect', pid: route.pid, session: route.session });
  };
  assert.equal((await label()).inspect, 1);
  assert.equal((await snapshot()).snapshot.busy, false);
  await session.extensionRunner.emit({type:'message_end',message:{role:'assistant',stopReason:'error',errorMessage:'quota'}});
  await session.extensionRunner.emit({type:'agent_settled',aborted:false});
  assert.equal((await label()).startup,'failed');
  assert.equal((await snapshot()).snapshot.lastError, 'quota');
  await session.extensionRunner.emit({type:'message_end',message:{role:'assistant',stopReason:'toolUse',content:[]}});
  assert.equal((await label()).startup,'started');
  await writeFile(path.join(root,'client.mjs'),clientModule('second'));
  // A successful response may be recorded even if publishing its label was interrupted.
  session.sessionManager.appendMessage({ role:'assistant', content:[{type:'text',text:'Started before publication'}], api:'openai-completions', provider:'fixture', model:'fixture', stopReason:'stop', timestamp:Date.now(), usage:{input:0,output:0,cacheRead:0,cacheWrite:0,totalTokens:0,cost:{input:0,output:0,cacheRead:0,cacheWrite:0,total:0}} });
  await writeFile(path.join(root,'label.json'),JSON.stringify({...(await label()),startup:'pending'}));
  await session.reload();
  assert.equal((await snapshot()).snapshot.events[0].text, 'Started before publication');
  assert.equal((await bridge().command('agent.inspect', { terminal: 'm/t2' })).version, 'second');
  const route = await label();
  const history = await requestAgentMessage(route, { action: 'history', pid: route.pid, session: route.session });
  assert.equal(history.outcome, 'history');
  assert.equal(history.items.at(-1).text, 'Started before publication');
  const viewLabelPath = path.join(root, 'view-labels.json');
  const previousFailure = 'Pi could not reopen: its launch environment changed';
  await writeFile(viewLabelPath, JSON.stringify({ 'herdr.view': 'tui', 'herdr.rpc.error': previousFailure }));
  const switchPane = session => requestAgentMessage(route, { action: 'pane-rpc', pid: route.pid, session });
  const viewLabels = async () => JSON.parse(await readFile(viewLabelPath, 'utf8'));
  assert.match((await switchPane('old-session')).error, /message identity changed/);
  assert.equal((await viewLabels())['herdr.rpc.error'], previousFailure);
  // Fail the real handoff callback's owner lookup, after its IPC route is published.
  // Core errors can contain private paths or credentials; only the stage may cross IPC.
  const ownerFailurePath = path.join(root, 'owner-failure');
  await writeFile(ownerFailurePath, 'private core failure /secret/path');
  const failedOwner = await requestAgentMessage(route, {
    action: 'pane-rpc', resultVersion: 3, attemptId: 'owner-error', pid: route.pid, session: route.session,
  });
  assert.deepEqual(failedOwner, { outcome: 'unknown', stage: 'handoff', reasonCode: 'internal', handoffStage: 'owner' });
  await rm(ownerFailurePath);
  for (let attempt = 0; attempt < 2; attempt++) {
    assert.deepEqual(await switchPane(route.session), { error: 'This launch does not support GUI v2.' });
    assert.deepEqual(await viewLabels(), { 'herdr.view': 'tui', 'herdr.rpc.error': '' });
  }
  assert.deepEqual(await requestAgentMessage(route, {
    action: 'pane-rpc', resultVersion: 3, attemptId: 'native-test', pid: route.pid, session: route.session,
  }), { outcome: 'refused', code: 'unavailable' });
  assert.equal((await label()).startup,'started');
  await session.extensionRunner.emit({type:'message_end',message:{role:'assistant',stopReason:'error',errorMessage:'later quota'}});
  await session.extensionRunner.emit({type:'agent_settled',aborted:false});
  const featurePath = path.join(root, 'herdr-features.json');
  await writeFile(featurePath, JSON.stringify({ version: 1, workflow: false, usage: true, usageSince: 0 }));
  await session.reload();
  assert.deepEqual(session.getAllTools().filter(tool => tool.name === 'agent'), []);
  let disabledBridge;
  bus.emit('herdr:bridge', { provide: value => { disabledBridge = value; } });
  assert.equal(disabledBridge, undefined);
  const event = { type: 'before_agent_start', prompt: 'fixture', systemPrompt: '', systemPromptOptions: { sections: {} } };
  await session.extensionRunner.emit(event);
  assert.equal(event.systemPromptOptions.sections.herdr, undefined);
  await writeFile(featurePath, JSON.stringify({ version: 1, workflow: true, usage: false, usageSince: 0 }));
  await session.reload();
  assert.deepEqual(session.getAllTools().filter(tool => tool.name === 'agent').map(tool => tool.name), ['agent']);
  assert.equal(bridge().version, 1);
  assert.equal((await label()).startup,'started');
 } finally {
  if(session){await session.extensionRunner.emit({type:'session_shutdown',reason:'quit'});session.dispose()}
  for(const [key,value] of prior){if(value===undefined)delete process.env[key];else process.env[key]=value}
  await rm(root,{recursive:true,force:true});
 }
});
