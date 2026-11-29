from pathlib import Path
from urllib.parse import urlparse
from urllib.request import Request, urlopen
import hashlib, json, sqlite3, sys, re, time
from playwright.sync_api import sync_playwright, expect

# Use a fresh synthetic root exported by synthetic_server_binary.
root = Path(sys.argv[1]).resolve()
assert (root / '.sasoo-rust-isolated-fixture').read_text() == 'synthetic-only\n'
out = Path(sys.argv[2]).resolve() if len(sys.argv) > 2 else Path(__file__).resolve().parent
out.mkdir(parents=True, exist_ok=True)
base = 'http://127.0.0.1:5179'
requests, errors, blocked = [], [], []
def api(path):
    return json.load(urlopen(Request('http://127.0.0.1:19871'+path,headers={'Authorization':'Bearer synthetic-token'})))

for attempt in range(100):
    try:
        api('/api/papers')
        break
    except OSError:
        if attempt == 99: raise
        time.sleep(0.1)

with sync_playwright() as p:
    browser = p.chromium.launch(headless=True)
    page = browser.new_page(viewport={'width':1440,'height':1000})
    page.on('pageerror',lambda e: errors.append(str(e)))
    page.on('console',lambda e: errors.append(e.type+': '+e.text) if e.type in ('error','warning') else None)
    page.on('response',lambda r: requests.append({'method':r.request.method,'status':r.status,'path':urlparse(r.url).path}) if '/api/' in r.url else None)
    def route(r):
        if r.request.url.startswith((base,'data:','blob:')): r.continue_()
        else: blocked.append(r.request.url);r.abort()
    page.route('**/*',route)
    page.goto(base+'/#/library'); page.wait_for_load_state('networkidle')
    expect(page.get_by_text('synthetic',exact=True)).to_be_visible()
    page.get_by_text('synthetic',exact=True).click()
    page.wait_for_url('**/#/workbench/1'); page.wait_for_selector('canvas');page.wait_for_load_state('networkidle')
    assert api('/api/papers/1')['text_ready'] is True
    assert page.get_by_role('button',name='다음 페이지',exact=True).is_disabled()
    # Exercise actual PDF text selection and keyboard focus.
    selected=page.locator('.textLayer').evaluate("""el=>{const node=Array.from(el.querySelectorAll('span')).find(x=>x.textContent.includes('Synthetic Study'));const range=document.createRange();range.selectNodeContents(node);const selection=window.getSelection();selection.removeAllRanges();selection.addRange(range);return selection.toString();}""")
    assert 'Synthetic Study' in selected
    page.get_by_role('separator').focus();page.keyboard.press('ArrowRight')
    assert page.get_by_role('separator').get_attribute('aria-valuenow')
    page.screenshot(path=str(out/'workbench-pending-1440.png'),full_page=True)
    page.get_by_role('button',name='분석 시작',exact=True).click()
    dialog=page.get_by_role('dialog');expect(dialog).to_contain_text('실제 공급사 호출과 비용 청구는 없어요')
    dialog.get_by_role('button',name='분석 시작',exact=True).click()
    expect(page.get_by_text('Partial',exact=True).first).to_be_visible(timeout=20000)
    expect(page.get_by_text('Unknown',exact=False).first).to_be_visible()
    status=api('/api/analysis/1/status');results=api('/api/analysis/1/results')
    assert status['runtime_state']=='completed' and status['overall_status']=='partial'
    assert status['total_cost_usd'] is None
    costs=api('/api/settings/cost')
    assert costs['totals']['total_cost_usd'] is None
    assert costs['totals']['total_tokens_in'] is None and costs['totals']['total_tokens_out'] is None
    page.get_by_role('button',name='종합',exact=True).click()
    problem=results['current_results']['synthesis']['problem_sentence']
    expect(page.get_by_text(problem,exact=False).first).to_be_visible()
    page.screenshot(path=str(out/'workbench-synthesis-1440.png'),full_page=True)
    page.locator('button[aria-pressed]').filter(has_text=re.compile('^레시피$')).click()
    expect(page.get_by_text(results['current_results']['recipe']['title'],exact=False).first).to_be_visible()
    page.get_by_role('button',name='요약',exact=True).click()
    expect(page.get_by_role('button',name='보고서 내보내기',exact=True)).to_be_disabled()
    for name in ['읽기 안내','용어 사전','그림','표']:
        page.locator('button[aria-pressed]').filter(has_text=re.compile('^'+name+'$')).click()
    page.get_by_role('button',name='라이브러리',exact=True).click();page.wait_for_url('**/#/library');page.locator('table.library-table').wait_for();expect(page.get_by_text('synthetic',exact=True)).to_be_visible()
    expect(page.get_by_text('Partial',exact=True)).to_be_visible()
    page.screenshot(path=str(out/'library-partial-1440.png'),full_page=True)
    page.get_by_text('synthetic',exact=True).click();page.wait_for_selector('canvas')
    page.get_by_role('button',name='종합',exact=True).click()
    expect(page.get_by_text(problem,exact=False).first).to_be_visible()
    page.set_viewport_size({'width':768,'height':900})
    page.wait_for_load_state('networkidle')
    dimensions=page.evaluate('({scroll:document.documentElement.scrollWidth,width:window.innerWidth})')
    assert dimensions['scroll']<=dimensions['width'], dimensions
    page.screenshot(path=str(out/'workbench-synthesis-768.png'),full_page=True)
    page.get_by_role('button',name='라이브러리',exact=True).click();page.wait_for_url('**/#/library');page.locator('table.library-table').wait_for();expect(page.get_by_text('synthetic',exact=True)).to_be_visible()
    expect(page.get_by_text('synthetic',exact=True)).to_be_visible()
    page.get_by_role('link',name='설정',exact=True).click();expect(page.get_by_role('heading',name='설정',exact=True)).to_be_visible()
    expect(page.get_by_text('Unknown',exact=False).first).to_be_visible()
    page.wait_for_load_state('networkidle')
    page.get_by_text('Unknown',exact=True).first.scroll_into_view_if_needed()
    page.screenshot(path=str(out/'settings-unknown-768.png'),full_page=True)
    browser.close()

with sqlite3.connect(f'file:{root / "sasoo.db"}?mode=ro',uri=True) as db:
    execution=db.execute('SELECT e.execution_id,e.state FROM runtime_executions e JOIN runtime_paper_epochs p ON p.current_execution_id=e.execution_id').fetchone()
    ledger=db.execute('SELECT state,COUNT(*) FROM runtime_requests GROUP BY state').fetchall()
    relative,digest=db.execute("SELECT v.relative_path,v.artifact_sha256 FROM runtime_artifact_versions v JOIN runtime_latest l ON l.version_id=v.version_id WHERE l.resource_key='analysis/synthesis'").fetchone()
artifact=(root/'analysis-artifacts'/relative).read_bytes()
assert hashlib.sha256(artifact).hexdigest()==digest
assert json.loads(json.loads(artifact)['result'])['problem_sentence']==problem
assert execution[1]=='completed' and ledger==[('settled',5)]
assert not errors,errors
assert not blocked,blocked
assert all(200<=r['status']<300 for r in requests),requests
assert len([r for r in requests if r['method']=='POST'])==1
(out/'browser-results.json').write_text(json.dumps({'evidence':'synthetic full product entrypoint, no injected DB states','root':str(root),'requests':requests,'errors':errors,'blocked':blocked,'execution':execution,'ledger':ledger,'selected_text':selected,'dimensions':dimensions,'synthesis_sha256':digest,'ui_http_db_match':True},ensure_ascii=False,indent=2)+'\n')
print('Full Workbench browser flow passed; UI/HTTP/DB matched.')
