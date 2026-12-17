/// Made-up apps for the tests and the screenshots: the shapes of `docs/apps.md`, no real names.
library;

const appsBody = '''
{"at":"2026-12-17T15:12:51Z","problems":["hostb: could not be reached"],
 "apps":[
  {"id":"shop","title":"Shop: the public site","org":"Acme","group":"","kind":"web",
   "source":"dokploy","where":"hosta","name":"shop-web-1a2b","project":"Shop",
   "status":"up","in_use":true,"evidence":"deployed today",
   "domains":["shop.example.org","www.shop.example.org"],
   "created":"2025-12-20T10:38:19.711Z","last_deploy":"2026-12-16T13:33:30.690Z",
   "deploy_state":"done","env_vars":3,"admin_cli":false,"has_manifest":true},
  {"id":"survey","title":"","org":"Acme","source":"dokploy","where":"hosta",
   "status":"error","in_use":true,"domains":[],"env_vars":12,"admin_cli":false},
  {"id":"mail","title":"Mail server","org":"","source":"dokploy","where":"hosta",
   "status":"up","in_use":true,"env_vars":8,"admin_cli":true},
  {"id":"old-bot","org":"","source":"dokploy","where":"hosta","status":"stopped",
   "in_use":false,"env_vars":2,"admin_cli":false},
  {"id":"metrics","org":"","source":"systemd","where":"boxa","status":"up","in_use":true},
  {"id":"gpu-1","org":"","source":"aws-ec2","where":"eu-north-1","status":"down","in_use":false},
  {"no":"id"}
 ]}''';

const appBody = '''
{"id":"shop","title":"Shop: the public site","org":"Acme","kind":"web",
 "source":"dokploy","where":"hosta","name":"shop-web-1a2b","project":"Shop",
 "status":"up","in_use":true,"evidence":"deployed today",
 "domains":["shop.example.org","www.shop.example.org"],
 "last_deploy":"2026-12-16T13:33:30.690Z","deploy_state":"done","env_vars":3,
 "admin_cli":false,"admin":{"cli":"none","where":"container","service":""},
 "env_names":["DATABASE_URL","NODE_ENV","PORT"],"notes":"Ask before a deploy on Fridays.",
 "repo":{"path":"/srv/shop","github":"acme/shop","branch":"main"},
 "actions":["deploy","restart","stop"],
 "delete":{"sentence":"delete shop and its domains for good",
           "what":["the service shop-web-1a2b","its 2 domains","its Dokploy record"],
           "volumes":true}}''';

const envBody = '''
{"imported":true,"vars":[
 {"name":"DATABASE_URL","secret":true,"len":96,"value":null,"state":"conflict","has_prev":false},
 {"name":"NODE_ENV","secret":false,"len":10,"value":"production","state":"synced","has_prev":true},
 {"name":"PORT","secret":false,"len":4,"value":"3000","state":"to_push","has_prev":false}]}''';

const eventsBody = '''
{"events":[
 {"rev":181,"ts":"2026-12-17T10:00:00Z","app":"shop","kind":"deploying","detail":""},
 {"rev":183,"ts":"2026-12-17T10:05:00Z","app":"shop","kind":"deploy_failed","detail":"build exited 1"},
 {"rev":182,"ts":"2026-12-17T10:01:00Z","app":"shop","kind":"env_changed","detail":"PORT"}]}''';
