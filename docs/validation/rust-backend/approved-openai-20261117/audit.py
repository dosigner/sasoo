from pathlib import Path
from decimal import Decimal
import sqlite3,json,base64,hashlib
root=Path('/tmp/sasoo-approved-openai-20261117-one-run')
conn=sqlite3.connect((root/'sasoo.db').as_uri()+'?mode=ro',uri=True)
rows=conn.execute('SELECT r.request_id,r.state,r.terminal,r.spec_json,u.usage_state,u.payload_json FROM runtime_requests r LEFT JOIN runtime_usage_events u ON u.request_id=r.request_id ORDER BY r.created_at_ms').fetchall()
requests=[];cost=Decimal(0);unknown=0
for request_id,state,terminal,spec,usage_state,payload in rows:
 spec=json.loads(spec);record=json.loads(payload) if payload else {};usage=record.get('usage',{})
 tin=usage.get('tokens_in');tout=usage.get('tokens_out');cached=usage.get('tokens_cached') or 0
 price=None
 if usage_state=='reported' and tin is not None and tout is not None:
  rate_in,rate_out=(Decimal('.20'),Decimal('.75')) if tin>272000 else (Decimal('.10'),Decimal('.50'))
  cached_rate=rate_in/10
  price=((tin-cached)*rate_in+cached*cached_rate+tout*rate_out)/1000000;cost+=price
 else: unknown+=1
 wire=json.loads(base64.b64decode(record['raw_response_b64'])) if record.get('raw_response_b64') else {}
 requests.append({'request_id':request_id,'state':state,'terminal':terminal,'model_requested':spec['spec']['model'],'model_returned':wire.get('model'),'response_id':wire.get('id'),'response_status':wire.get('status'),'request_sha256':spec.get('request_sha256'),'usage_state':usage_state,'tokens_in':tin,'tokens_out':tout,'tokens_cached':cached,'estimated_cost_usd':str(price) if price is not None else None})
artifacts=[]
for key,relative,digest,meta in conn.execute('SELECT resource_key,relative_path,artifact_sha256,metadata_json FROM runtime_artifact_versions'):
 path=root/'analysis-artifacts'/relative;actual=hashlib.sha256(path.read_bytes()).hexdigest();assert actual==digest
 artifacts.append({'resource_key':key,'sha256':digest,'verdict':json.loads(meta).get('verdict')})
summary={'evidence':'actual OpenAI validation worker, one approved run','execution':conn.execute('SELECT execution_id,state FROM runtime_executions').fetchall(),'request_count':len(rows),'requests':requests,'unknown_usage_count':unknown,'usage_based_estimated_cost_usd':str(cost),'provider_invoice_verified':False,'reservation_usd':[r[0] for r in conn.execute('SELECT reservation_decimal FROM runtime_permits')],'artifacts':artifacts,'latest_count':conn.execute('SELECT COUNT(*) FROM runtime_latest').fetchone()[0]}
assert len(rows)<=6 and all(r['model_requested']=='gpt-6-luna' for r in requests)
assert sum(Decimal(r) for r in summary['reservation_usd'])<=Decimal('1.40')
Path(__file__).with_name('results.json').write_text(json.dumps(summary,ensure_ascii=False,indent=2)+'\n')
print(json.dumps({k:summary[k] for k in ['execution','request_count','unknown_usage_count','usage_based_estimated_cost_usd','latest_count']}))
