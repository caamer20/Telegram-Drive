import { expect, test } from '@playwright/test';
import { workspaceFixture } from './workspace-fixture';

test('offline packs expose complete counts and retry only eligible failed files across pages',async({page})=>{
  await workspaceFixture(page,'hub');
  await page.evaluate(()=>{
    const win=window as any,state=win.__workspaceTest,api=win.__TAURI_INTERNALS__;
    const invoke=api.invoke;
    const pack=(id:string,statuses:string[],status='error')=>({
      id,ownerId:'1',name:id,status,createdAt:1,updatedAt:2,wifiOnly:false,activeRun:null,expiresAt:null,
      files:statuses.map((status,index)=>({status,downloadedBytes:status==='ready'?1024:0,
        file:{...state.snapshot.files[0],id:index+1,key:'saved:'+(index+1),name:'Photo '+(index+1)+'.jpg'}})),
    });
    state.actions=[];
    state.online=true;
    const packs=[pack('Mixed trip',[...Array(100).fill('ready'),'unsupported','error']),
      pack('Vault trip',['unsupported']),pack('Past trip',['expired'],'expired'),pack('Paused trip',['pending'],'paused')];
    api.invoke=async(command:string,args:any={})=>{
      if(command==='cmd_offline_packs_list')return {ownerId:'1',packs,freeBytes:1000000,reserveBytes:100,network:{known:true,connected:state.online,wifi:true}};
      if(command==='cmd_offline_pack_action'){state.actions.push(args);return null;}
      return invoke(command,args);
    };
  });
  const open=page.getByRole('button',{name:'Offline packs',exact:true});
  await open.click();
  const row=(name:string)=>page.getByRole('article').filter({hasText:name});
  const mixed=row('Mixed trip');
  const retry=mixed.getByRole('button',{name:'Retry file Photo 102.jpg'});
  await expect(mixed).toContainText('Ready: 100');
  await expect(mixed).toContainText('Needs retry: 1');
  await expect(mixed).toContainText('Unsupported: 1');
  await expect(row('Vault trip').getByRole('button',{name:/Retry/})).toHaveCount(0);
  await expect(row('Past trip').getByRole('button',{name:/Retry|Resume/})).toHaveCount(0);
  await expect(row('Paused trip').getByRole('button',{name:'Resume'})).toBeEnabled();
  await mixed.getByRole('button',{name:'Show files'}).click();
  await expect(mixed.getByRole('button',{name:'Open offline Photo 1.jpg',exact:true})).toBeEnabled();
  await expect(retry).toHaveCount(0);
  await mixed.getByRole('button',{name:'Needs retry: 1'}).click();
  await expect(retry).toBeEnabled();
  await page.evaluate(()=>{(window as any).__workspaceTest.online=false;});
  await expect(retry).toBeDisabled({timeout:6500});
  expect(await page.evaluate(()=>(window as any).__workspaceTest.actions)).toEqual([]);
  await page.evaluate(()=>{(window as any).__workspaceTest.online=true;});
  await expect(retry).toBeEnabled({timeout:6500});
  await retry.click();
  await expect.poll(()=>page.evaluate(()=>(window as any).__workspaceTest.actions)).toEqual([
    {ownerId:'1',packId:'Mixed trip',fileKey:'saved:102',action:'retry_file'},
  ]);
});
