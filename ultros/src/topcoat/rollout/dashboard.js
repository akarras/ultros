(() => {
  "use strict";
  const $ = id => document.getElementById(id);
  const number = x => x.toLocaleString("en-US");
  const percent = (n,d) => d ? (n*100/d).toFixed(1)+"%" : "—";
  const date = s => new Date(s*1000).toISOString().slice(0,16).replace("T"," ")+" UTC";
  const methods = {rollout:"Rollout", aa:"A/A", ab:"A/B"};
  const el = (tag, text, cls) => {
    const node = document.createElement(tag);
    node.textContent = text;
    if (cls) node.className = cls;
    return node;
  };
  let token = "", data = null, tool = "item", pending = null, session = 0;
  function error(text) {
    $("error").textContent = text;
    $("error").hidden = !text;
    if (text) $("error").scrollIntoView({block:"nearest"});
  }
  function lock() {
    ++session;
    token = ""; data = null; pending = null; tool = "item";
    $("token").value = "";
    $("confirm").close();
    $("console").hidden = $("tools").hidden = true;
    for (const id of ["kpis","nav","switch","activity","details","results","gap-list","change-note",
      "sync","host","lock-title","lock-note","running","heading","mode-status","window","live",
      "legend","explain","target","volume","message"]) $(id).replaceChildren();
    $("config").reset(); $("calculator").reset();
    for (const bar of $("split").children) bar.style.removeProperty("width");
    $("sizing").open = $("gaps").open = false;
    $("stop").hidden = $("experiment").hidden = true;
    $("stop-all").disabled = $("apply").disabled = true;
    $("apply").textContent = "Enrollment locked";
    $("config-title").textContent = "Allocation preview";
    $("auth").hidden = false;
    error("");
    $("token").focus();
  }
  async function api(route, payload) {
    const response = await fetch("/topcoat/api/"+route, {
      method: payload ? "POST" : "GET", credentials:"omit", redirect:"error",
      mode:"same-origin", cache:"no-store", referrerPolicy:"no-referrer",
      headers: {Authorization:"Bearer "+token,"Content-Type":"application/json"},
      body:payload ? JSON.stringify(payload) : undefined
    });
    if (response.status === 401) throw new Error("Could not unlock the console. Check the operator token.");
    if (!response.ok) throw new Error(response.status===422 ?
      "Check the method, coverage and duration." : (await response.text()).slice(0,180));
    return payload ? null : response.json();
  }
  function table(container, label, headings, rows) {
    const wrap = el("div","","scroll"), grid = el("table","");
    grid.setAttribute("aria-label",label);
    const header = grid.createTHead().insertRow();
    headings.forEach(name => {
      const th = el("th",name);
      th.scope = "col"; header.append(th);
    });
    const body = grid.createTBody();
    rows.forEach(values => {
      const row = body.insertRow();
      values.forEach((value,i) => {
        const td = row.insertCell(); td.dataset.head = headings[i]; td.textContent = value;
      });
    });
    wrap.append(grid); container.replaceChildren(wrap);
  }
  const sum = (rows, field="events") => rows.reduce((n,row)=>n+row[field],0);
  const count = (rows,...types) => sum(rows.filter(row=>types.includes(row.outcome)));
  const served = ["labs","rollout","ab_variant"];
  const selected = () => data.tools.find(t=>t.tool===tool);
  const rule = () => data.plan.rules.find(r=>r.tool===tool);
  // A different build may still be serving a plan this replica ignores.
  const stored = r => !!r && !r.stopped && r.end>data.now;
  function summary() {
    const rows = data.counts.filter(r=>r.source!=="preference");
    const complete = count(rows,"complete","fallback","locale","full");
    const topcoat = sum(rows.filter(r=>served.includes(r.source)&&r.outcome==="complete"));
    const stats = [
      ["Documents",number(complete),"Completed responses"],
      ["Topcoat served",number(topcoat),percent(topcoat,complete)+" of documents"],
      ["Automatic fallbacks",number(count(rows,"fallback","locale")),number(count(rows,"full"))+" Classic view requests"],
      ["Errors",number(count(rows,"http_error","error")),number(count(rows,"dropped"))+" interrupted"],
      ["Labs changes",number(count(data.counts,"join"))+" / "+number(count(data.counts,"leave")),"Joins / exits · actions"]
    ];
    $("kpis").replaceChildren(...stats.map(([key,value,note])=>{
      const box=el("div",""), dd=el("dd",value);
      dd.append(el("small",note)); box.append(el("dt",key),dd); return box;
    }));
    $("sync").textContent = "Rev "+data.plan.revision+" · "+date(data.now).slice(11);
    $("host").textContent = data.host==="cookie" ? "Labs opt-in" : "Host disabled";
    $("lock").classList.toggle("ready",data.can_start);
    $("lock-title").textContent = !data.release ? "Automatic enrollment locked" :
      data.can_start ? "Manual releases enabled" : "Study controls disabled";
    $("lock-note").textContent = !data.release ?
      "Full feature parity is pending. You can preview allocations here. This replica cannot assign browsers." :
      !data.can_start ? "The server must be in Labs opt-in mode to run a study." :
      data.local_revision!==data.plan.revision ? "This replica has not loaded the current plan. Check the other replica too." :
      "This replica has loaded the current plan. No automatic increases.";
    $("gap-list").replaceChildren(...data.gaps.map(g=>el("li",g)));
    $("gaps").hidden = !!data.release;
    const n = data.tools.filter(t=>t.active).length;
    const plans = data.plan.rules.filter(stored).length;
    $("running").textContent = n+" active";
    if(plans>n) $("lock-note").textContent+=" A stored plan is inactive here but may still run on another replica. You can stop it here.";
    $("stop-all").disabled = !plans;
    $("nav").replaceChildren(); $("switch").replaceChildren();
    data.tools.forEach(t=>{
      const r = data.plan.rules.find(r=>r.tool===t.tool);
      const button = el("button",t.name);
      button.type="button"; button.dataset.tool=t.tool;
      button.append(el("span",t.active ? methods[r.mode]+" "+r.percent+"%" : stored(r)?"Stored":"Off",t.active?"active":""));
      button.addEventListener("click",()=>select(t.tool));
      $("nav").append(button); $("switch").add(new Option(t.name+(t.active?" · active":stored(r)?" · stored":""),t.tool));
    });
    select(tool);
    $("message").textContent="Loaded revision "+data.plan.revision;
  }
  function traffic() {
    const rows = data.counts.filter(r=>r.tool===tool);
    const groups = [
      ["Classic",["classic","candidate"]],["Labs",["labs"]],["Rollout",["rollout"]],
      ["A/A · A",["aa_control"]],["A/A · B",["aa_variant"]],
      ["A/B · A",["ab_control"]],["A/B · B",["ab_variant"]]
    ];
    const output=[];
    for(const [key,origins] of groups) {
      const group=rows.filter(r=>origins.includes(r.source));
      if(!group.length && !["Classic","Labs"].includes(key)) continue;
      const good=group.filter(r=>r.outcome==="complete"), n=sum(good);
      output.push([key,number(n),n ? (sum(good,"elapsed_us")/1000/n).toFixed(1)+" ms":"—",
        n ? (sum(good,"bytes")/1024/n).toFixed(1)+" KiB":"—",
        number(count(group,"fallback","locale")),number(count(group,"error","http_error")),number(count(group,"dropped"))]);
    }
    table($("activity"),"Recent document delivery by source",
      ["Source","Completed","Mean delivery","Mean HTML","Fallbacks","Errors","Dropped"],output);
    $("details").replaceChildren(...[["full","Classic view"],["locale","Language fallback"],["fallback","Other fallback"],["redirect","Redirects"]].map(([k,name])=>{
      const span=el("span",name);span.prepend(el("b",number(count(rows,k))));return span;
    }),el("p","Delivery and uncompressed HTML averages exclude fallbacks and interruptions. These per-document totals can span multiple releases.","hint"));
    const candidates=sum(rows.filter(r=>r.source==="candidate"));
    $("volume").textContent=selected().active ? "Study running. See first visits above for measured assignments." :
      number(candidates)+" qualifying Classic page loads during hours without a study. Repeat visits count. The number of distinct browsers can only be lower or equal.";
  }
  // Newcombe's independent-proportion interval using the Wilson limits
  // of each arm. Use only at the planned end of a single fixed comparison.
  function difference(arms,metric) {
    const z=1.95996398454;
    const [a,b]=arms.map(arm=>{
      const n=arm.assigned, p=arm[metric]/n, mid=(p+z*z/(2*n))/(1+z*z/n);
      const width=z*Math.sqrt(p*(1-p)/n+z*z/(4*n*n))/(1+z*z/n);
      return {p,lower:mid-width,upper:mid+width};
    });
    const delta=b.p-a.p;
    const lo=delta-Math.hypot(b.p-b.lower,a.upper-a.p);
    const hi=delta+Math.hypot(b.upper-b.p,a.p-a.lower);
    const fmt=p=>(p*100).toFixed(2);
    return "B minus A was "+fmt(delta)+" percentage points. The 95% interval runs from "+fmt(lo)+" to "+fmt(hi)+" points.";
  }
  const outcome = () => tool==="item" ? "visible market result within 2 seconds" : "delivery without a fallback";
  function sizing() {
    const baseline=$("baseline"), gain=$("gain");
    if (!baseline.validity.valid || !gain.validity.valid) return null;
    const b=Math.round(baseline.valueAsNumber*10), g=Math.round(gain.valueAsNumber*10);
    return b>0 && g>0 && b+g<1000 ? {baseline_tenths:b,gain_tenths:g} : null;
  }
  function target(assumptions) {
    const p=assumptions.baseline_tenths/1000, gain=assumptions.gain_tenths/1000;
    const q=p+gain, m=(p+q)/2;
    return Math.ceil(((1.95996398454*Math.sqrt(2*m*(1-m))+.84162123357*Math.sqrt(p*(1-p)+q*(1-q)))/gain)**2);
  }
  function study() {
    const r=rule();
    $("experiment").hidden = !r || r.mode==="rollout";
    if ($("experiment").hidden) return;
    $("window").textContent = methods[r.mode]+" · "+date(r.start)+" → "+date(r.end);
    const output=$("results");
    if(data.now>=r.start+35*86400) {
      output.replaceChildren(el("p","The complete study is outside the retention period."));
      return;
    }
    const arms=["control","variant"].map(arm=>data.arms.find(a=>a.study===r.study&&a.arm===arm));
    const rows=arms.map((a,i)=>{
      const n=a?.assigned || 0;
      const line=[i===0?"A · Classic":r.mode==="aa"?"B · Classic":"B · Topcoat",number(n)];
      line.push(number(a?.delivered||0),a?.median_origin_ms==null?"—":a.median_origin_ms.toFixed(1)+" ms",
        number(a?.fallbacks||0),number(a?.failed||0),number(n-(a?.observed||0)));
      return line;
    });
    table(output,"Delivery of the first document",["Group","Assigned","Delivered","Median origin","Fallbacks","Failed","Pending / lost"],rows);
    const note = (text,cls="hint")=>output.append(el("p",text,cls));
    const [a,b]=arms.map(x=>x?.assigned||0);
    const unconfirmed=arms.reduce((n,arm)=>n+(arm?.unconfirmed||0),0);
    if(unconfirmed) note(number(unconfirmed)+" assignments have neither a delivery record nor a browser report. This can happen during a pending or failed write. Refresh after the next flush.","warning");
    const imbalance=a+b>=20 && (a-b)**2/(a+b)>10.828;
    if(imbalance) note("Check assignment counts. The observed split differs substantially from 50/50.","warning");
    if(tool==="item") {
      const timing=el("div","");
      output.append(el("h4","Visible market result"),timing);
      table(timing,"Visibility of the first result",["Group","In 2s","Rate","Median visible","Timeout","Hidden","Missing"],
        arms.map((arm,i)=>[rows[i][0],number(arm?.ready||0),percent(arm?.ready,arm?.assigned),
          arm?.median_ms==null?"—":arm.median_ms.toFixed(0)+" ms",
          number(arm?.timeout||0),number(arm?.hidden||0),number((arm?.assigned||0)-(arm?.reported||0))]));
      note("Ready within 2 seconds uses all assigned browsers, including missing reports. Median uses visible prices or verified empty results only.");
    } else {
      note("Delivery is measured at the origin. Completed without a fallback in A and B respectively, "+
        arms.map(arm=>percent(arm?.delivered,arm?.assigned)).join(" and ")+".");
    }
    const coverage=tool==="item"?"reported":"observed";
    const uneven=a && b && Math.abs(arms[0][coverage]/a-arms[1][coverage]/b)>.05;
    if(uneven) note("Report coverage differs by more than 5 points. Investigate missing results before comparing groups.","warning");
    if (r.stopped) return note("Ended manually. Treat this sample as incomplete.");
    if (r.mode==="aa") return note("Both groups use Classic. Use this study to check assignment, coverage and baseline rates.");
    const goal=target(r.sizing);
    note("Planned outcome · "+outcome()+". Target "+number(goal)+" browsers per group, assuming "+
      (r.sizing.baseline_tenths/10)+"% in Classic and a gain of "+(r.sizing.gain_tenths/10)+" points.");
    if (data.now<r.end) return note("Monitoring only. Wait for the planned end before interpreting differences.");
    if (Math.min(a,b)<goal) return note("The study ended below its planned sample. Treat the result as inconclusive.","warning");
    if (unconfirmed || imbalance || uneven || !arms.every(arm=>arm[coverage]>0)) return note("Check data quality before drawing conclusions.","warning");
    note(difference(arms,tool==="item"?"ready":"delivered"));
  }
  function select(id) {
    tool=id;
    $("switch").value=id;
    for(const btn of $("nav").children) btn.setAttribute("aria-pressed",String(btn.dataset.tool===id));
    $("heading").textContent=selected().name;
    const r=rule(), active=selected().active, open=stored(r), frozen=open && (!active || r.mode!=="rollout");
    $("mode-status").textContent=active ? methods[r.mode]+" · "+r.percent+"%" : open?"Inactive here":r?.stopped?"Stopped":r&&r.end<=data.now?"Expired":"Off";
    $("config-title").textContent=active?"Current allocation":open?"Stored allocation":data.can_start?"New study":"Allocation preview";
    $("live").textContent=open?"Expires "+date(r.end):"No assignments";
    $("mode").value=open?r.mode:"rollout";
    $("percent").value=open?r.percent:1;
    $("days").value=open?(r.end-r.start)/86400:14;
    $("baseline").value=open&&r.sizing?r.sizing.baseline_tenths/10:80;
    $("gain").value=open&&r.sizing?r.sizing.gain_tenths/10:5;
    $("mode").disabled=$("days").disabled=open;
    $("percent").disabled=frozen;
    $("stop").hidden=!open;
    $("apply").disabled=!data.can_start || frozen;
    $("apply").textContent=!data.can_start?"Enrollment locked":open&&!active?"Stop first":frozen?"Fixed split":active?"Review coverage":"Review start";
    traffic(); study(); preview();
  }
  function preview() {
    const n=$("percent").valueAsNumber, method=$("mode").value;
    const valid=Number.isInteger(n)&&n>=1&&n<=100;
    const size=valid?n:0;
    $("sizing").hidden=method!=="ab";
    for(const input of [$("baseline"),$("gain")]) input.disabled=method!=="ab" || stored(rule());
    const assumptions=sizing();
    const days=$("days").valueAsNumber;
    if (valid && assumptions && Number.isInteger(days) && days>=1 && days<=28) {
      const group=target(assumptions);
      const total=Math.ceil(200*group/n);
      $("target").textContent="For "+outcome()+", plan for "+number(group)+" per group. At "+n+"% coverage, plan for "+number(total)+" eligible browsers over "+days+" days, about "+number(Math.ceil(total/days))+" per day.";
    } else $("target").textContent="Check coverage and duration. Use a positive gain and a final rate below 100%.";
    const pieces=method==="rollout" ? [size,0,100-size] : [size/2,size/2,100-size];
    const labels=method==="aa"?["B · Classic","A · Classic","Outside test"]:["Topcoat","Classic control",method==="rollout"?"Classic":"Outside test"];
    $("legend").replaceChildren(...pieces.map((p,i)=>{
      $("split").children[i].style.width=p+"%";
      const label=el("span",p+"% "+labels[i]);
      label.hidden=p===0;
      return label;
    }));
    $("explain").textContent=!valid?"Choose an integer percentage from 1 to 100.":
      method==="rollout"?"Percent of eligible browsers. Increasing coverage preserves existing assignments. Labs choices take priority.":
      "Coverage includes both groups. Each gets half. The split and duration are fixed. New assignments stop two minutes before the end.";
  }
  async function load() {
    const here=session;
    try {
      const result=await api("state");
      if(here!==session)return;
      data=result; summary(); error("");
      $("auth").hidden=true; $("console").hidden=$("tools").hidden=false;
    } catch(e) {
      if(here!==session)return;
      lock(); error(e.message||"Unable to load data.");
    }
  }
  function review(edit,text) {
    if(!data || (!data.can_start&&!edit.action.startsWith("stop"))) return;
    pending={revision:data.plan.revision,edit};
    $("change-note").textContent=text+" This changes both web replicas. Existing Labs preferences stay in effect.";
    $("confirm").showModal();
  }
  $("auth").addEventListener("submit",event=>{
    event.preventDefault(); token=$("token").value; $("token").value=""; ++session; load();
  });
  $("refresh").onclick=load;
  $("signout").onclick=lock;
  $("switch").onchange=event=>select(event.target.value);
  $("config").oninput=preview;
  $("config").onsubmit=event=>{
    event.preventDefault();
    if(!data?.can_start || $("apply").disabled) return;
    const coverage=$("percent").valueAsNumber, mode=$("mode").value, days=$("days").valueAsNumber;
    if(selected().active) review({action:"resize",tool,percent:coverage},"Set "+selected().name+" to "+coverage+"% coverage?");
    else {
      const edit={action:"start",tool,percent:coverage,mode,days};
      let note="";
      if(mode==="ab") {
        edit.sizing=sizing();
        if(!edit.sizing) { $("sizing").open=true; $("baseline").focus(); return; }
        note=" This fixes the target at "+number(target(edit.sizing))+" browsers per group for "+outcome()+".";
      }
      review(edit,"Start "+methods[mode]+" for "+selected().name+" with "+coverage+"% coverage for "+days+" days?"+note);
    }
  };
  $("stop").onclick=()=>review({action:"stop",tool},"Stop "+selected().name+" now?");
  $("stop-all").onclick=()=>review({action:"stop_all"},"Stop every automated study now?");
  $("cancel").onclick=()=>$("confirm").close();
  $("confirm").onclose=()=>{pending=null;};
  $("commit").onclick=async()=>{
    if(!pending)return;
    const here=session, update=pending;
    pending=null; $("confirm").close();
    try {
      await api("change",update);
      if(here===session) await load();
    } catch(e) { if(here===session) error(e.message); }
  };
  addEventListener("pagehide",lock);
})();
