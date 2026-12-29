// Einstellungen für Admins (Benutzer, Zugriff von außen, Steam, CurseForge, Protokoll) und das eigene Konto
import{tr,lang as LANG,LANGS,MODES,COLORS,setLang,setLook}from'./i18n.js';
import{clockHint,h,raw,say,option,api,ask,toast,work,field,secret,panel,form,count,session,serverPath}from'./ui.js';

const title=(t,lead)=>h('div',{class:'head'},h('div',{},h('h1',{},t),lead&&h('p',{class:'lead',style:'margin-top:6px'},lead)));
const lead=(...t)=>h('p',{class:'lead',style:'margin-bottom:18px'},...t);

/// Alles, was das ganze Panel betrifft, je Bereich ein Reiter
export function settingsPage(all,wanted){const tab=all[wanted]?wanted:Object.keys(all)[0],view=all[tab][0]();
return{e:h('div',{},title('Einstellungen'),h('nav',{class:'tabs','aria-label':'Bereiche'},Object.entries(all).map(([k,v])=>h('a',{href:'#/einstellungen/'+k,'aria-current':k==tab?'page':null},v[1]))),view.e),tick:view.tick}}

export function usersPage(){const list=h('div'),name=h('input',{required:true,autocomplete:'off'}),pw=h('input',{type:'password',minLength:8,autocomplete:'new-password',required:true}),role=h('select',{},option('Normaler Benutzer','user'),option('Admin','admin'));
async function load(){const l=await api('/api/users');list.replaceChildren(...l.map(u=>{const p=h('input',{type:'password',minLength:8,required:true,placeholder:'Neues Passwort','aria-label':`Neues Passwort für ${u.name}`,autocomplete:'new-password'}),change=form({class:'inline wide',hidden:true,style:'max-width:460px'},async()=>{await api('/api/users',{name:u.name,role:u.role,password:p.value});toast(`Passwort von ${u.name} geändert.`);load()},secret(p),h('button',{},'Passwort speichern')),fixed=u.main||u.name==session.me.name;
return h('div',{class:'line'},h('span',{},h('b',{},raw(u.name)),h('small',{},u.main?'Hauptkonto, darf alles. Andere Admins können es nicht ändern.':u.role=='admin'?'Admin, darf alles':u.servers.length?['Server: ',u.servers.flatMap((s,i)=>[i?', ':'',h('a',{href:'#'+serverPath(s,'einstellungen')},raw(s))])]:'Noch kein Server freigegeben',u.twofactor&&h('span',{class:'tag on'},'Zwei-Faktor an'))),
h('div',{class:'actions'},!fixed&&h('button',{class:'quiet',onclick:()=>{change.hidden=!change.hidden;p.focus()}},'Neues Passwort'),!fixed&&u.twofactor&&h('button',{class:'quiet',onclick:async()=>{if(await ask(`Zwei-Faktor-Anmeldung von ${u.name} ausschalten?`,u.role=='admin'?`Danach reicht das Passwort. ${u.name} wird überall abgemeldet, eine Steam-Anmeldung und ein CurseForge-Schlüssel des Profils werden entfernt.`:`Danach reicht das Passwort. ${u.name} wird überall abgemeldet.`,'Ausschalten',true)){await api('/api/users/twofactor',{name:u.name});toast(`Zwei-Faktor-Anmeldung von ${u.name} ausgeschaltet.`);load()}}},'Zwei-Faktor ausschalten'),!fixed&&h('button',{class:'quiet',onclick:async()=>{const up=u.role=='user';if(await ask(up?`${u.name} zum Admin machen?`:`${u.name} die Admin-Rechte nehmen?`,up?'Admins dürfen alles, auf jedem Server.':`${u.name} sieht danach nur noch Server, die du freigibst.`,up?'Zum Admin machen':'Admin-Rechte nehmen')){await api('/api/users',{name:u.name,role:up?'admin':'user'});load()}}},u.role=='user'?'Zum Admin machen':'Admin-Rechte nehmen'),!fixed&&h('button',{class:'quiet danger',onclick:async()=>{if(await ask(`${u.name} löschen?`,'Das Konto und alle Freigaben dafür sind danach weg. Die Server bleiben.','Benutzer löschen',true)){await api('/api/users',{name:u.name,delete:true});toast(`${u.name} gelöscht.`);load()}}},'Löschen')),change)}))}
load();return{e:h('div',{},lead('Welche Server jemand sieht und was dort erlaubt ist, legst du beim Server unter „Einstellungen“ fest.'),h('section',{class:'panel'},list),
panel('Benutzer anlegen',form({class:'stack',style:'margin-top:14px'},async e=>{await api('/api/users',{name:name.value,password:pw.value,role:role.value});toast(`${name.value} angelegt.`);e.target.reset();load()},h('div',{class:'fields'},field('Benutzername',name),field('Passwort',secret(pw),'Mindestens 8 Zeichen'),field('Rolle',role)),h('button',{class:'primary'},'Benutzer anlegen'))))}}

/// Für alle: Farben, Sprache und Passwort des eigenen Profils
export function accountPage(){const me=session.me,a=h('input',{type:'password',autocomplete:'current-password',required:true}),b=h('input',{type:'password',minLength:8,autocomplete:'new-password',required:true});
const save=async()=>{setLook(me.mode,me.color);await api('/api/me',{mode:me.mode,color:me.color,lang:me.lang});setLang(me.lang)};
const pick=(title,key,all,swatch)=>h('fieldset',{class:'choice'},h('legend',{},title),Object.entries(all).map(([v,label])=>h('label',{},h('input',{type:'radio',name:key,value:v,checked:(Object.hasOwn(all,me[key])?me[key]:'')==v,onchange:()=>{me[key]=v;save()}}),swatch&&h('span',{class:'swatch','data-color':v||'kiefer','aria-hidden':'true'},h('i'),h('i'),h('i')),h('span',{},label))));
const lang=h('select',{onchange:()=>{me.lang=lang.value;save()}},option('Wie der Browser',''),...Object.entries(LANGS).map(([k,n])=>new Option(n,k)));lang.value=LANGS[me.lang]?me.lang:'';
return{e:h('div',{},title('Mein Konto',`Angemeldet als ${me.name}.`),
panel('Aussehen',h('div',{class:'stack',style:'margin-top:14px'},h('p',{class:'lead'},'Gilt nur für dein Profil, auf jedem Gerät, an dem du dich anmeldest.'),pick('Farbe','color',COLORS,true),pick('Helligkeit','mode',MODES),h('div',{class:'fields'},field('Sprache',lang)))),
panel('Passwort ändern',form({class:'stack',style:'margin-top:14px'},async e=>{await api('/api/password',{old:a.value,new:b.value});e.target.reset();toast('Passwort geändert. Andere Geräte wurden abgemeldet.')},h('div',{class:'fields'},field('Altes Passwort',secret(a)),field('Neues Passwort',secret(b),'Mindestens 8 Zeichen')),h('button',{class:'primary'},'Passwort ändern'))),
twoFactor())}}

/// Zwei-Faktor-Anmeldung des eigenen Kontos: aus, einrichten, Notfallcodes zeigen, an
function twoFactor(){const box=h('div',{class:'stack',style:'margin-top:14px'}),pw=h('input',{type:'password',autocomplete:'current-password',required:true}),code=h('input',{autocomplete:'one-time-code',maxLength:20,required:true,spellcheck:false}),note=h('p',{class:'error',role:'status'});
const send=body=>api('/api/twofactor',body).finally(()=>{say(note,clockHint());note.hidden=!note.textContent;code.value=''});
const show=(...kids)=>{pw.value=code.value='';note.hidden=true;box.replaceChildren(...kids)};
async function load(){const j=await api('/api/twofactor');j.on?on(j.left):off()}
const off=()=>show(h('p',{class:'lead'},'Beim Anmelden brauchst du dann außer dem Passwort einen Code aus einer App auf deinem Handy, zum Beispiel Aegis, 2FAS oder Google Authenticator. Wer nur dein Passwort kennt, kommt nicht hinein.'),
form({class:'stack wide'},async()=>setup(await send({do:'begin',password:pw.value})),h('div',{class:'fields'},field('Passwort',secret(pw))),h('button',{class:'primary'},'Einrichten')));
const setup=j=>{const late=clockHint();show(h('p',{},'1. Scanne diesen Code mit der App.'),qrCode(j.qr,'QR-Code für die Zwei-Faktor-Anmeldung'),h('p',{class:'lead'},'Geht das nicht, tippe diesen Schlüssel in der App ein:'),h('code',{class:'key'},raw(j.secret.match(/.{4}/g).join(' '))),h('p',{},'2. Gib den Code ein, den die App jetzt zeigt.'),note,
form({class:'inline',style:'max-width:460px'},async()=>{const r=await send({do:'confirm',code:code.value});toast('Zwei-Faktor-Anmeldung eingeschaltet. Andere Geräte wurden abgemeldet.');codes(r.codes)},Object.assign(code,{ariaLabel:tr('Code aus der App'),placeholder:tr('Code')}),h('button',{class:'primary'},'Einschalten'),h('button',{type:'button',class:'quiet',onclick:off},'Abbrechen')));say(note,late);note.hidden=!late;code.focus()};
const codes=list=>show(h('h3',{},'Deine Notfallcodes'),h('p',{},'Damit kommst du hinein, wenn dein Handy weg ist. Jeder gilt nur einmal. Sie werden nur jetzt angezeigt: Schreib sie auf oder speichere sie an einem sicheren Ort, nicht nur auf dem Handy.'),h('pre',{class:'codes'},raw(list.join('\n'))),
h('div',{class:'actions'},h('button',{class:'primary',onclick:load},'Ich habe sie gesichert'),h('button',{onclick:()=>{const a=h('a',{href:URL.createObjectURL(new Blob([list.join('\n')+'\n'])),download:'instanceforge-notfallcodes.txt'});a.click();setTimeout(()=>URL.revokeObjectURL(a.href),1000)}},'Als Datei speichern')));
const on=left=>{show(h('p',{},h('span',{class:'tag on',style:'margin:0'},'Eingeschaltet')),h('p',{class:left>2?'lead':'error'},left==1?'Noch 1 Notfallcode übrig.':`Noch ${left} Notfallcodes übrig.`),h('p',{class:'lead'},'Für neue Notfallcodes und zum Ausschalten brauchst du dein Passwort und einen Code. Ausschalten geht auch mit einem Notfallcode.'),note,
form({class:'stack wide'},async e=>{const off_=e.submitter?.value=='off';if(off_&&!await ask('Zwei-Faktor-Anmeldung ausschalten?','Danach reicht zum Anmelden wieder das Passwort.','Ausschalten',true))return;
const r=await send({do:off_?'off':'codes',password:pw.value,code:code.value});if(off_){toast('Zwei-Faktor-Anmeldung ausgeschaltet.');off()}else codes(r.codes)},h('div',{class:'fields'},field('Passwort',secret(pw)),field('Code',code)),h('div',{class:'actions'},h('button',{value:'codes'},'Neue Notfallcodes'),h('button',{class:'quiet danger',value:'off'},'Ausschalten'))))};
load().catch(()=>{});return panel('Zwei-Faktor-Anmeldung',box)}

/// Immer dunkel auf hell, sonst erkennen ihn manche Kameras nicht
function qrCode(rows,label){const ns='http://www.w3.org/2000/svg',s=document.createElementNS(ns,'svg'),p=document.createElementNS(ns,'path');s.setAttribute('viewBox',`0 0 ${rows.length} ${rows.length}`);s.setAttribute('class','qr');s.setAttribute('role','img');s.setAttribute('aria-label',tr(label));
p.setAttribute('d',rows.flatMap((r,y)=>[...r].map((c,x)=>c=='1'?`M${x} ${y}h1v1h-1z`:'')).join(''));s.append(p);return s}

export function steamPage(){const box=h('div',{class:'stack'}),log=h('pre',{class:'console small','aria-label':'Ausgabe von Steam'}),msg=h('p',{role:'status'});let shown;
const user=h('input',{required:true,autocomplete:'off'}),pw=h('input',{type:'password',required:true,autocomplete:'new-password'}),code=h('input',{required:true,maxLength:8,autocomplete:'one-time-code'});
const cancel=()=>h('button',{type:'button',class:'quiet',onclick:async()=>{await api('/api/steam/cancel',{});tick()}},'Abbrechen');
const picture=h('div'),byQr=h('p',{class:'lead'},'Mit QR-Code angemeldet. Steam kennt diese Anmeldung als „DepotDownloader“. Nach dem Abmelden kannst du sie zusätzlich in der Steam-App unter den autorisierten Geräten entfernen.');
const views={
account:()=>[msg,h('p',{class:'lead'},'Dieses Steam-Konto gehört nur zu deinem Profil. Andere Benutzer sehen es nicht und können damit keine Server laden oder updaten.'),byQr,h('button',{class:'danger',onclick:async e=>{const b=e.target;if(await ask('Steam-Konto abmelden?','Server, die dieses Konto brauchen, lassen sich erst nach einer neuen Anmeldung wieder laden oder updaten.','Abmelden',true)){await work(b,'Wird abgemeldet …',()=>api('/api/steam/logout',{}));tick()}}},'Abmelden')],
login:()=>[msg,h('div',{class:'stack'},h('h2',{},'Mit QR-Code'),h('p',{class:'lead'},'Du scannst einen Code mit der Steam-App auf deinem Handy. Dein Passwort gibst du dabei nirgends ein.'),h('div',{},h('button',{class:'primary',onclick:async()=>{await api('/api/steam',{qr:true});tick()}},'QR-Code anzeigen'))),h('h2',{},'Mit Passwort'),form({class:'stack wide'},async()=>{try{await api('/api/steam',{user:user.value,password:pw.value})}finally{pw.value=''}tick()},h('div',{class:'fields'},field('Accountname',user),field('Passwort',pw,'Wird nur an Steam übergeben und nicht gespeichert.')),h('div',{class:'actions'},h('button',{class:'primary'},'Bei Steam anmelden'),h('small',{class:'muted'},'Einen Code brauchst du nur, wenn Steam danach fragt.')))],
qr:()=>[msg,picture,cancel(),log],
code:()=>[msg,form({class:'inline',style:'max-width:460px'},async()=>{await api('/api/steam/code',{code:code.value});code.value='';tick()},Object.assign(code,{ariaLabel:tr('Steam-Guard-Code'),placeholder:tr('Code')}),h('button',{class:'primary'},'Code absenden'),cancel()),log],
wait:()=>[msg,cancel(),log]};
async function tick(){const j=await api('/api/steam',null,{quiet:true}),v=['code','qr'].includes(j.step)?j.step:['busy','confirm'].includes(j.step)?'wait':j.user?'account':'login';
if(v!=shown){shown=v;box.replaceChildren(...views[v]());if(v=='code')code.focus()}
byQr.hidden=!j.by_qr;if(v=='qr'&&picture.rows!=j.qr.join()){picture.rows=j.qr.join();picture.replaceChildren(qrCode(j.qr,'QR-Code für die Anmeldung bei Steam'))}
msg.className=j.step=='error'&&v=='login'?'error':'';if(log.textContent!=j.log)log.textContent=j.log||'';
say(msg,v=='account'?`Angemeldet als ${j.user}`:{busy:'Anmeldung läuft, bitte warten …',confirm:'Bestätige die Anmeldung jetzt in der Steam-App auf deinem Handy.',qr:'Scanne den Code mit der Steam-App auf deinem Handy und bestätige dort die Anmeldung.',code:(j.again?tr('Der Code war falsch oder abgelaufen.')+' ':'')+tr(j.source=='app'?'Gib den aktuellen Code aus der Steam-App auf deinem Handy ein.':'Steam hat dir einen Code per E-Mail geschickt. Gib ihn hier ein.'),error:j.error}[j.step]||'Noch kein Steam-Konto angemeldet.')}
tick();return{e:h('div',{},lead('Manche Spiele lädt Steam nur für Konten, die sie besitzen.'),h('section',{class:'panel'},box)),tick}}

export function cursePage(){const box=h('div',{class:'stack'}),key=h('input',{type:'password',autocomplete:'off',required:true,placeholder:tr('API-Schlüssel'),ariaLabel:tr('API-Schlüssel')}),msg=h('p',{role:'status'});
const views={
set:()=>[msg,h('p',{class:'lead'},'Dieser Schlüssel gehört nur zu deinem Profil. Andere Benutzer können ihn weder sehen noch verwenden.'),h('button',{class:'danger',onclick:async()=>{if(await ask('API-Schlüssel entfernen?','Modpacks von CurseForge lassen sich erst mit einem neuen Schlüssel wieder einrichten.','Entfernen',true)){await api('/api/curseforge',{key:''});toast('Schlüssel entfernt.');load()}}},'Entfernen')],
none:()=>[msg,h('p',{class:'lead'},'Du bekommst ihn kostenlos unter ',h('a',{href:'https://console.curseforge.com/',target:'_blank',rel:'noopener'},'console.curseforge.com'),' bei „API Keys“. Er gehört nur zu deinem Profil, andere Benutzer können ihn weder sehen noch verwenden.'),
form({class:'inline wide'},async()=>{await api('/api/curseforge',{key:key.value});key.value='';toast('Schlüssel gespeichert.');load()},key,h('button',{class:'primary'},'Speichern'))]};
async function load(){const j=await api('/api/curseforge');say(msg,j.set?j.end?`API-Schlüssel hinterlegt, er endet auf ${j.end}`:'API-Schlüssel hinterlegt':'Noch kein Schlüssel hinterlegt.');box.replaceChildren(...views[j.set?'set':'none']())}
load();return{e:h('div',{},lead('Für Modpacks von CurseForge brauchst du einen eigenen API-Schlüssel.'),h('section',{class:'panel'},box))}}

export function auditPage(){const srv=h('select',{'aria-label':'Server',onchange:()=>load()}),usr=h('select',{'aria-label':'Benutzer',onchange:()=>load()}),rows=h('tbody'),note=h('p',{class:'note muted',role:'status'}),more=h('button',{class:'more',hidden:true},'Mehr anzeigen');
const fill=(e,all,l)=>{const v=e.value;e.replaceChildren(option(all,''),...[...new Set(v?[...l,v]:l)].map(x=>new Option(x)));e.value=v};
const time=t=>new Date(t*1000).toLocaleString(LANG=='de'?'de-DE':LANG=='en'?navigator.languages.find(l=>l.startsWith('en-'))||'en-GB':LANG,{dateStyle:'short',timeStyle:'medium'});
const row=x=>h('tr',{},h('td',{},time(x.t)),h('td',{},raw(x.user)),h('td',{},raw(x.server||'–')),h('td',{},x.what,x.error&&h('small',{class:'error'},tr('Nicht ausgeführt:')+' '+tr(x.error)),x.n>1&&h('small',{class:'muted'},x.n==2?`Danach noch einmal, um ${time(x.last)}`:`Danach noch ${count(x.n-1)}-mal, zuletzt ${time(x.last)}`)));
async function load(){const path=`/api/audit?server=${encodeURIComponent(srv.value)}&user=${encodeURIComponent(usr.value)}`,j=await api(path);fill(srv,'Alle Server',j.servers);fill(usr,'Alle Benutzer',j.users);say(note,j.total?j.total==1?'1 Eintrag':`${count(j.total)} Einträge`:'Noch keine Einträge.');rows.replaceChildren(...j.rows.map(row));
const next=n=>{more.hidden=!n;more.onclick=()=>work(more,'Lädt …',async()=>{const k=await api(path+'&offset='+n);rows.append(...k.rows.map(row));next(k.next)})};next(j.next)}
load();return{e:h('div',{},lead('Wer hat wann was gemacht?'),h('div',{class:'finder'},srv,usr,h('button',{onclick:()=>load()},'Aktualisieren')),note,h('section',{class:'panel'},h('div',{class:'scroll'},h('table',{},h('thead',{},h('tr',{},['Zeit','Benutzer','Server','Aktion'].map(t=>h('th',{},t)))),rows))),more)}}

/// Eigene Adresse mit HTTPS. Eingerichtet wird sie vom Hilfsdienst des Installers, siehe src/https.rs
export function httpsPage(){const name=h('input',{required:true,placeholder:'panel.example.org',autocomplete:'off',spellcheck:false,inputMode:'url'}),light=h('span',{class:'lamp',role:'status'}),info=h('p',{class:'lead'}),link=h('a',{target:'_blank',rel:'noopener'}),save=h('button',{class:'primary'},'Einrichten'),off=h('button',{type:'button',class:'quiet danger'},'Ausschalten'),dns=h('small'),box=h('div'),here=()=>j&&location.hostname==j.domain;let j,key;
const label=()=>say(save,!j.domain?'Einrichten':name.value.trim()==j.domain&&j.state!='ready'?'Noch einmal versuchen':'Adresse ändern');name.oninput=label;
async function send(domain){await api('/api/https',{domain});key=null;await tick()}
off.onclick=async()=>{if(await ask('Zugriff von außen ausschalten?',here()?'Du benutzt das Panel gerade über diese Adresse. Danach erreichst du es nur noch im Heimnetz oder direkt auf dem Rechner.':'Das Panel ist danach nur noch im Heimnetz oder direkt auf dem Rechner erreichbar. Die Spielserver laufen weiter.','Ausschalten',true)){name.value='';await send('')}};
const setup=form({class:'stack'},async()=>{if(here()&&name.value!=j.domain&&!await ask('Adresse ändern?','Du benutzt das Panel gerade über die alte Adresse. Sie geht danach nicht mehr.','Adresse ändern',true))return;await work(save,'Wird eingerichtet …',()=>send(name.value))},h('div',{class:'fields'},field('Adresse',name,'Ein Name, der auf deinen Internetanschluss zeigt.')),h('div',{class:'actions'},save,off));
const views={
none:()=>[h('p',{},'Dieses Panel wurde nicht mit dem Installer eingerichtet. Stell für den Zugriff von außen selbst einen Reverse-Proxy mit HTTPS davor, zum Beispiel Caddy.')],
all:()=>[h('section',{class:'panel stack'},h('div',{},light),h('p',{},link),info,setup),
panel('Das brauchst du dafür',h('ol',{class:'needs'},
h('li',{},h('b',{},'Einen Namen'),h('span',{},'Eine eigene Domain oder ein kostenloser DynDNS-Name. Viele Router haben DynDNS eingebaut.'),dns),
h('li',{},h('b',{},'Offene Ports im Router'),h('span',{},j.local?`Leite 80 und 443 (TCP) an ${j.local} weiter, dazu die Ports deiner Spielserver.`:'Leite 80 und 443 (TCP) an diesen Rechner weiter, dazu die Ports deiner Spielserver.'),h('span',{},`Port ${j.port} bleibt zu, er ist unverschlüsselt.`)),
h('li',{},h('b',{},'Eine öffentliche IPv4-Adresse'),h('span',{},'Manche Anschlüsse haben keine eigene (DS-Lite, CGNAT). Dort hilft nur ein VPN oder ein gemieteter Server.')))),
h('p',{class:'note muted'},'Das Zertifikat kommt von Let’s Encrypt und wird von selbst erneuert. Ist auf dem Rechner eine Firewall an (ufw oder firewalld), werden 80 und 443 dort mit geöffnet.')]};
const texts={off:['Aus','s-stopped','Das Panel ist nur im Heimnetz oder direkt auf dem Rechner erreichbar.'],busy:['Wird eingerichtet …','s-wait','Das dauert beim ersten Mal ein bis zwei Minuten.'],waiting:['Wartet auf das Zertifikat …','s-wait','Prüfe die Punkte unten. Es wird von selbst weiter versucht.'],ready:['Eingerichtet','s-running','Das Zertifikat ist gültig. Nimm lange Passwörter, das Panel steht jetzt im Internet.'],error:['Hat nicht geklappt','s-stopped','']};
async function tick(){j=await api('/api/https',null,{quiet:true});const v=j.available?'all':'none';
if(key!=v){box.replaceChildren(...views[v]());if(key===undefined||key===null)name.value=j.domain||'';key=v}
if(v=='none')return;const[t,c,i]=texts[j.state];light.className='lamp '+c;say(light,t);info.className=j.state=='error'?'error':'lead';
say(info,j.state=='error'?tr(j.error)+'.':j.detail?tr(i)+' '+tr('Let’s Encrypt meldet:')+' '+j.detail:i);
link.parentNode.hidden=j.state!='ready';link.href='https://'+j.domain;link.textContent='https://'+j.domain;off.hidden=!j.domain;label();
dns.hidden=!j.domain;say(dns,j.points?.length?`${j.domain} zeigt auf ${j.points.join(', ')}.`:`${j.domain} zeigt noch nirgends hin.`)}
tick().catch(()=>{});return{e:h('div',{},lead('So erreicht ihr das Panel auch unterwegs, verschlüsselt und unter einem eigenen Namen.'),box),tick}}

/// Stand der Regeln, die netguard.sh auf dem Rechner lädt. Ändern lässt sich hier nichts, dafür fehlen dem Panel die Rechte
export function guardPage(){const light=h('span',{class:'lamp',role:'status'}),info=h('p',{class:'lead'}),box=h('div',{class:'stack'}),file='/etc/instanceforge-lan.conf',unit='instanceforge-netguard';let last;
const code=t=>h('code',{},raw(t));
async function tick(){const j=await api('/api/netguard',null,{quiet:true}),now=JSON.stringify(j);if(now==last)return;last=now;
light.className='lamp '+(j.on?'s-running':'s-stopped');say(light,j.on?'Aktiv':'Nicht aktiv');
say(info,j.on?'Spielserver erreichen das Internet, aber nicht diesen Rechner, dein Heimnetz oder andere Spielserver. Spieler kommen weiterhin auf die Server.':'Spielserver und ihre Mods können diesen Rechner und Geräte in deinem Heimnetz erreichen.');
box.replaceChildren(h('section',{class:'panel stack'},h('div',{},light),info,j.error&&h('p',{class:'error'},j.error),
!j.available&&h('p',{},'Dieses Panel wurde nicht mit dem Installer eingerichtet, deshalb gibt es hier keinen Schutz.'),
j.available&&!j.on&&h('p',{},'Näheres zeigt dieser Befehl auf dem Rechner:',' ',code(['journalctl','-u',unit].join(' ')))),
...(j.available?[panel('Ausnahmen',h('p',{class:'lead'},'Braucht ein Plugin ein Gerät im Heimnetz, zum Beispiel eine Datenbank, trag es auf dem Rechner in diese Datei ein, je Zeile eine Adresse mit Port. Das kann nur root.'),
h('p',{},code(file)),h('p',{},'Beispiel:',' ',code('192.168.1.10:3306')),
j.open.length?h('ul',{},j.open.map(x=>h('li',{},code(x)))):h('p',{class:'muted'},'Zurzeit ist nichts freigegeben.'),
j.skipped.length>0&&h('p',{class:'error'},j.skipped[0]=='0'?'Die Datei wird übergangen: Sie muss root gehören, und nur root darf sie ändern können.':`Diese Zeilen sind ungültig und werden übergangen: ${j.skipped.join(', ')}`))]:[]))}
tick().catch(()=>{});return{e:h('div',{},lead('Mods sind fremde Programme. Der Netzschutz hält sie von deinen eigenen Geräten fern.'),box),tick}}
