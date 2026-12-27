//! QEMU-only real VirtIO-GPU controlq GET_DISPLAY_INFO transaction.
//! Exactly 1 request + 1 writable response descriptor; verify used ring
//! and full device reset BEFORE freeing 5 exclusively owned PMM frames.
//! No hardware GPU, disk, rendering, or unbounded DMA.
use core::sync::atomic::{fence,Ordering};
use limine::memmap::{
    Entry,MEMMAP_USABLE,MEMMAP_BOOTLOADER_RECLAIMABLE,
    MEMMAP_EXECUTABLE_AND_MODULES,MEMMAP_ACPI_RECLAIMABLE,MEMMAP_ACPI_NVS,
    MEMMAP_FRAMEBUFFER,
};
use x86_64::registers::control::Cr3;
use x86_64::structures::paging::{
    FrameAllocator,Mapper,OffsetPageTable,Page,PageTable,PageTableFlags,
    PhysFrame,Size4KiB,Translate,
};
use x86_64::{PhysAddr,VirtAddr};
use crate::{
    pci,pmm,serial,
    virtio_gpu_mmio_contract as mmio,
    virtio_gpu_transport_preflight_contract as off,
    virtio_gpu_notify_contract as notify,
    virtio_gpu_display_info_contract as display};
use wolfos_model::virtio_gpu_controlq_ro_contract as queue;

#[cfg(feature="qemu-virtio-gpu-edid-live-smoke")]
use crate::{virtio_gpu_edid_live_contract as live};
#[cfg(feature="qemu-virtio-gpu-edid-live-smoke")]
use wolfos_model::{virtio_gpu_edid_wire as edid, display_mode_policy as mode_policy};
#[cfg(feature="qemu-virtio-gpu-resource2d-smoke")]
use wolfos_model::virtio_gpu_resource2d_contract as resource;
#[cfg(feature="qemu-virtio-gpu-attach-backing-smoke")]
#[cfg(not(feature = "qemu-virtio-gpu-desktop-scanout-smoke"))]
use crate::virtio_gpu_backing_contract as backing;
#[cfg(feature="qemu-virtio-gpu-transfer2d-smoke")]
#[cfg(not(feature = "qemu-virtio-gpu-desktop-scanout-smoke"))]
use crate::virtio_gpu_transfer2d_contract as transfer;
#[cfg(feature="qemu-virtio-gpu-scanout-live-smoke")]
use wolfos_model::virtio_gpu_scanout_contract as scanout;
#[cfg(feature="qemu-virtio-gpu-edid-live-smoke")]
#[derive(Clone,Copy)]
struct EdidProof{
    size:u32,modes:usize,width:u32,height:u32,refresh_millihz:u32,
    monitor: wolfos_model::display_edid_base::MonitorIdentity,
    base_edid: [u8; wolfos_model::display_scale::EDID_BYTES],
    // Every advertised connector geometry, retained only so the display mode
    // catalog can prove each one is refused without host-verified GPU proof;
    // kept only where that catalog stage runs.
    #[cfg(feature="qemu-virtio-gpu-native-rollback-smoke")]
    geometries:[(u32,u32);wolfos_model::display_mode_catalog::MAX_CATALOG_ENTRIES],
    #[cfg(feature="qemu-virtio-gpu-native-rollback-smoke")]
    geometry_len:usize,
}
/// Real driver observations handed to the display mode catalog stage. None of
/// these fields is GPU timing evidence by itself; the catalog grades each one.
/// Built for the two stages that grade them: the desktop catalog reads the
/// device geometry and EDID refresh, the native catalog also every EDID mode.
#[derive(Clone,Copy)]
#[cfg(any(feature="qemu-virtio-gpu-native-rollback-smoke",feature="qemu-virtio-gpu-desktop-scanout-smoke"))]
struct CatalogFacts{
    device_width:u32, device_height:u32,
    #[cfg(feature="qemu-virtio-gpu-native-rollback-smoke")]
    edid_mode_count:usize,
    edid_refresh_millihz:u32,
    #[cfg(feature="qemu-virtio-gpu-native-rollback-smoke")]
    edid_geometries:[(u32,u32);wolfos_model::display_mode_catalog::MAX_CATALOG_ENTRIES],
    #[cfg(feature="qemu-virtio-gpu-native-rollback-smoke")]
    edid_geometry_len:usize,
}
#[cfg(any(feature="qemu-virtio-gpu-native-rollback-smoke",feature="qemu-virtio-gpu-desktop-scanout-smoke"))]
impl CatalogFacts{
    const EMPTY:Self=Self{
        device_width:0,device_height:0,
        #[cfg(feature="qemu-virtio-gpu-native-rollback-smoke")]
        edid_mode_count:0,
        edid_refresh_millihz:0,
        #[cfg(feature="qemu-virtio-gpu-native-rollback-smoke")]
        edid_geometries:[(0,0);wolfos_model::display_mode_catalog::MAX_CATALOG_ENTRIES],
        #[cfg(feature="qemu-virtio-gpu-native-rollback-smoke")]
        edid_geometry_len:0,
    };
}
#[cfg(feature="qemu-virtio-gpu-edid-live-smoke")]
fn query_edid(vas:&[u64;FRAMES],frames:&[u64;FRAMES],port:u64)
    ->Result<EdidProof,&'static str>{
    // Prior QEMU device MMIO probe proved a minimum of one scanout.
    query_edid_on(vas,frames,port,1,0,2,0x574f_4c46_4544_4944)
}

/// GET_EDID for `scanout` of `scanouts` as completion `next_idx` of the
/// control queue, on the same request and response pages.
#[cfg(feature="qemu-virtio-gpu-edid-live-smoke")]
fn query_edid_on(vas:&[u64;FRAMES],frames:&[u64;FRAMES],port:u64,
    scanouts:u32,scanout:u32,next_idx:u16,request_fence:u64)
    ->Result<EdidProof,&'static str>{
    let request=edid::encode_get_edid(
        edid::VIRTIO_GPU_F_EDID,scanouts,scanout,1,request_fence
    ).map_err(|_|"request_contract")?;
    // Completions so far are next_idx - 1; this one takes the next slot.
    let slot=u64::from(next_idx-1);
    let request_ptr=vas[3] as *mut u8;
    let response_ptr=vas[4] as *mut u8;
    // First DMA has completed. Scrub the old response before reuse.
    unsafe{core::ptr::write_bytes(response_ptr,0,edid::RESPONSE_LEN);}
    for n in 0..edid::RESPONSE_LEN{
        if unsafe{response_ptr.add(n).read_volatile()}!=0{
            return Err("response_not_zero");
        }
    }
    for (i,b) in request.bytes.iter().copied().enumerate(){
        unsafe{request_ptr.add(i).write_volatile(b);}
    }
    let desc=vas[0] as *mut Desc;
    unsafe{
        desc.write_volatile(Desc{
            addr:frames[3].to_le(),len:(edid::REQUEST_LEN as u32).to_le(),
            flags:1u16.to_le(),next:1u16.to_le(),
        });
        desc.add(1).write_volatile(Desc{
            addr:frames[4].to_le(),len:(edid::RESPONSE_LEN as u32).to_le(),
            flags:2u16.to_le(),next:0,
        });
        ((vas[1]+4+slot*2)as *mut u16).write_volatile(0u16.to_le());
    }
    fence(Ordering::SeqCst);
    unsafe{((vas[1]+2)as *mut u16).write_volatile(next_idx.to_le());}
    fence(Ordering::SeqCst);
    unsafe{(port as *mut u16).write_volatile(0u16.to_le());}
    for _ in 0..2_000_000u32{
        if u16::from_le(unsafe{
            ((vas[2]+2)as *const u16).read_volatile()
        })>=next_idx{break;}
        core::hint::spin_loop();
    }
    fence(Ordering::SeqCst);
    let idx=u16::from_le(unsafe{((vas[2]+2)as *const u16).read_volatile()});
    let head=u32::from_le(unsafe{((vas[2]+4+slot*8)as *const u32).read_volatile()});
    let len=u32::from_le(unsafe{((vas[2]+8+slot*8)as *const u32).read_volatile()});
    if let Err(e)=live::validate_at(true,next_idx,idx,head,len){
        serial::write_fmt(format_args!(
            "WOLFOS_VIRTIO_GPU_EDID_LIVE_FAIL second_used={e:?} idx={idx} head={head} len={len}\n"
        ));
        return Err("used_ring");
    }
    let mut data=[0u8;edid::RESPONSE_LEN];
    for (i,b) in data.iter_mut().enumerate(){
        *b=unsafe{response_ptr.add(i).read_volatile()};
    }
    let verified=match edid::decode_get_edid(request,1,&data){
        Ok(v) if v.scanout!=scanout=>return Err("edid_for_another_scanout"),
        Ok(v)=>v,
        Err(e)=>{
            let t=u32::from_le_bytes([data[0],data[1],data[2],data[3]]);
            let size=u32::from_le_bytes([data[24],data[25],data[26],data[27]]);
            serial::write_fmt(format_args!(
                "WOLFOS_VIRTIO_GPU_EDID_LIVE_FAIL decode={e:?} type={t} size={size}\n"
            ));
            return Err("decode");
        }
    };
    // The genuine monitor EDID is not a GPU scanout timing proof. QEMU's
    // GET_DISPLAY_INFO does not specify a pixel-clock/link limit, so the
    // live path must refuse automatic (or manual) selection for now.
    if verified.choose_with_gpu_evidence(
        1,None,mode_policy::UserChoice::AUTOMATIC
    )!=Err(edid::VirtioEdidError::MissingGpuTimingEvidence){
        return Err("unproven_gpu_mode_accepted");
    }
    let mut preferred=verified.modes().first().copied().ok_or("zero_modes")?;
    for m in verified.modes(){
        if m.preferred{preferred=*m;break;}
    }
    #[cfg(feature="qemu-virtio-gpu-native-rollback-smoke")]
    let mut geometries=[(0u32,0u32);wolfos_model::display_mode_catalog::MAX_CATALOG_ENTRIES];
    #[cfg(feature="qemu-virtio-gpu-native-rollback-smoke")]
    let mut geometry_len=0usize;
    #[cfg(feature="qemu-virtio-gpu-native-rollback-smoke")]
    for m in verified.modes().iter().copied(){
        if geometry_len==geometries.len(){return Err("edid_geometry_overflow");}
        geometries[geometry_len]=(m.width,m.height);
        geometry_len+=1;
    }
    let size=u32::from_le_bytes([data[24],data[25],data[26],data[27]]);
    let mut base_edid = [0u8; wolfos_model::display_scale::EDID_BYTES];
    base_edid.copy_from_slice(
        &data[edid::EDID_OFFSET..edid::EDID_OFFSET + wolfos_model::display_scale::EDID_BYTES],
    );
    Ok(EdidProof{
        base_edid,
        size,modes:verified.modes().len(),width:preferred.width,
        height:preferred.height,refresh_millihz:preferred.refresh_millihz,
        monitor: verified.monitor(),
        #[cfg(feature="qemu-virtio-gpu-native-rollback-smoke")]
        geometries,
        #[cfg(feature="qemu-virtio-gpu-native-rollback-smoke")]
        geometry_len,
    })
}


/// What the dual-head proof found on the second scanout and how WolfDisplay
/// laid both out.
#[cfg(feature="qemu-virtio-gpu-dual-head-smoke")]
struct DualHeads{
    scanouts:u32,
    second:display::DisplayOne,
    edid:EdidProof,
    extended:[wolfos_model::display_layout::Rect;2],
    extended_bounds:wolfos_model::display_layout::Rect,
    mirrored_bounds:wolfos_model::display_layout::Rect,
    /// Where the pointer lands, moved right from scanout 0's last column:
    /// the output and the pixel on it.
    crossed:(u8,u32,u32),
    primary:u8,
}

/// The second head (ADR-0390): the device must say it has two scanouts and
/// GET_DISPLAY_INFO must show scanout 1 enabled. Then its EDID is read as
/// the queue's third completion, and WolfDisplay's layout places both
/// outputs from what the device reported. Nothing is drawn or set.
#[cfg(feature="qemu-virtio-gpu-dual-head-smoke")]
fn dual_heads(vas:&[u64;FRAMES],frames:&[u64;FRAMES],port:u64,selected:u16,
    all:&display::DisplayInfoAll,first:&display::DisplayOne)->Result<DualHeads,&'static str>{
    use wolfos_model::display_layout::{Arrangement,Layout};
    const FENCE:u64=0x574f_4c46_4544_4931;
    let scanouts=crate::virtio_gpu_device_mmio::SCANOUTS.load(Ordering::Acquire);
    if scanouts<2{return Err("one_scanout");}
    // Three completions must fit in the ring without wrapping onto the
    // first one's slot.
    if selected<3{return Err("queue_too_small");}
    let second=all.entry(1).ok_or("no_entry")?;
    if first.enabled!=1||second.enabled!=1{return Err("second_head_disabled");}
    let edid=query_edid_on(vas,frames,port,scanouts,1,3,FENCE)?;
    let mut layout=Layout::new(Arrangement::Extended);
    let a=layout.attach(0,first.width,first.height).map_err(|_|"attach_first")?;
    let b=layout.attach(1,second.width,second.height).map_err(|_|"attach_second")?;
    let extended=[layout.area(0).ok_or("area_first")?,layout.area(1).ok_or("area_second")?];
    let extended_bounds=layout.bounds().ok_or("bounds")?;
    let edge=(extended[0].x+extended[0].w as i32-1,extended[0].y+10);
    let to=layout.pointer(edge,(edge.0+5,edge.1)).ok_or("pointer")?;
    let landed=layout.locate(to.0,to.1).ok_or("pointer_lost")?;
    let crossed=(landed.connector,landed.x,landed.y);
    layout.arrange(Arrangement::Mirrored);
    let mirrored_bounds=layout.bounds().ok_or("mirror_bounds")?;
    layout.arrange(Arrangement::Extended);
    if (a.w,a.h,b.w,b.h)!=(first.width,first.height,second.width,second.height){
        return Err("attached_size");
    }
    let primary=layout.primary().ok_or("no_primary")?;
    Ok(DualHeads{scanouts,second,edid,extended,extended_bounds,mirrored_bounds,crossed,primary})
}

/// Report a recommendation, not a mode set or an applied desktop scale.
#[cfg(feature = "qemu-virtio-gpu-edid-live-smoke")]
fn report_display_scale(width: u32, height: u32, enabled: bool, base_edid: &[u8]) -> bool {
    use wolfos_model::display_scale::{self, Overrides, Panel, SizeSource};

    let Ok(size) = display_scale::physical_size(base_edid) else {
        return false;
    };
    // Only the actual enabled GET_DISPLAY_INFO scanout is eligible. EDID
    // preferred geometry is not proof of a currently active display mode.
    serial::write_fmt(format_args!("WOLFOS_DISPLAY_SCALE_EDID scanout=0 base="));
    for byte in base_edid {
        serial::write_fmt(format_args!("{byte:02x}"));
    }
    serial::write_line("");
    if !enabled {
        serial::write_line("WOLFOS_DISPLAY_SCALE_UNAVAILABLE scanout=0 reason=disabled applied=0");
        return true;
    }
    let Ok(decision) = display_scale::decide(
        Panel { width_px: width, height_px: height, size, touch: false },
        Overrides::default(),
    ) else {
        serial::write_line("WOLFOS_DISPLAY_SCALE_UNAVAILABLE scanout=0 reason=invalid_mode applied=0");
        return true;
    };
    let (source, mm_width, mm_height) = match size {
        Some(size) => {
            let source = match size.source {
                SizeSource::DetailedTiming => "detailed",
                SizeSource::BaseBlock => "base",
            };
            (source, size.width_mm, size.height_mm)
        }
        None => ("none", 0, 0),
    };
    serial::write_fmt(format_args!(
        "WOLFOS_DISPLAY_SCALE_PREVIEW scanout=0 width={} height={} source={} mm_width={} mm_height={} basis={:?} form={:?} quarters={} dpi_milli={} diagonal_centi_inch={} logical_width={} logical_height={} limited={} applied=0\n",
        width, height, source, mm_width, mm_height, decision.basis,
        decision.form_factor, decision.quarters, decision.dpi_milli.unwrap_or(0),
        decision.diagonal_centi_inch.unwrap_or(0), decision.logical_width,
        decision.logical_height, u8::from(decision.limited),
    ));
    true
}

#[cfg(feature="qemu-virtio-gpu-resource2d-smoke")]
fn send_resource_command(
    vas:&[u64;FRAMES], frames:&[u64;FRAMES], notify_port:u64,
    selected:u16, next_idx:u16, request:&[u8], request_fence:u64,
) -> Result<(),&'static str> {
    if request.is_empty() || request.len()>queue::PAGE_BYTES as usize {
        return Err("request_length");
    }
    let slot=resource::ring_slot(next_idx,selected).map_err(|_|"queue_slot")?;
    let request_ptr=vas[3] as *mut u8;
    let response_ptr=vas[4] as *mut u8;
    // EDID DMA has completed. Clear its entire 1056B response before
    // exposing this same PMM-owned page to a new 24B response.
    unsafe {
        core::ptr::write_bytes(response_ptr,0,edid::RESPONSE_LEN);
        core::ptr::write_bytes(request_ptr,0,queue::PAGE_BYTES as usize);
    }
    for n in 0..edid::RESPONSE_LEN {
        if unsafe { response_ptr.add(n).read_volatile() } != 0 {
            return Err("response_not_zero");
        }
    }
    for (i,b) in request.iter().copied().enumerate() {
        unsafe { request_ptr.add(i).write_volatile(b); }
    }
    let desc=vas[0] as *mut Desc;
    unsafe {
        desc.write_volatile(Desc {
            addr:frames[3].to_le(),len:(request.len() as u32).to_le(),
            flags:1u16.to_le(),next:1u16.to_le(),
        });
        desc.add(1).write_volatile(Desc {
            addr:frames[4].to_le(),len:(resource::RESPONSE_BYTES as u32).to_le(),
            flags:2u16.to_le(),next:0,
        });
        ((vas[1]+4+u64::from(slot)*2)as *mut u16).write_volatile(0u16.to_le());
    }
    fence(Ordering::SeqCst);
    unsafe { ((vas[1]+2)as *mut u16).write_volatile(next_idx.to_le()); }
    fence(Ordering::SeqCst);
    unsafe { (notify_port as *mut u16).write_volatile(0u16.to_le()); }
    for _ in 0..2_000_000u32 {
        if u16::from_le(unsafe{
            ((vas[2]+2)as *const u16).read_volatile()
        })>=next_idx { break; }
        core::hint::spin_loop();
    }
    fence(Ordering::SeqCst);
    let idx=u16::from_le(unsafe{((vas[2]+2)as *const u16).read_volatile()});
    let used=vas[2]+4+u64::from(slot)*8;
    let head=u32::from_le(unsafe{(used as *const u32).read_volatile()});
    let len=u32::from_le(unsafe{((used+4)as *const u32).read_volatile()});
    let mut response=[0u8;resource::RESPONSE_BYTES];
    if idx==next_idx {
        for (i,b) in response.iter_mut().enumerate() {
            *b=unsafe{response_ptr.add(i).read_volatile()};
        }
    }
    // The upper bound is a flavor constant, so an unexpected completion
    // index is still refused instead of being accepted as this request.
    #[cfg(feature="qemu-virtio-gpu-opaque-occlusion-smoke")]
    let max_index=resource::OPAQUE_OCCLUSION_MAX_INDEX;
    #[cfg(all(feature="qemu-virtio-gpu-window-move-smoke",
              not(feature="qemu-virtio-gpu-opaque-occlusion-smoke")))]
    let max_index=resource::WINDOW_MOVE_MAX_INDEX;
    #[cfg(all(feature="qemu-virtio-gpu-two-dirty-rects-smoke",
              not(feature="qemu-virtio-gpu-window-move-smoke")))]
    let max_index=resource::TWO_DIRTY_MAX_INDEX;
    #[cfg(all(feature="qemu-virtio-gpu-damage-live-smoke",
              not(feature="qemu-virtio-gpu-two-dirty-rects-smoke")))]
    let max_index=resource::DAMAGE_LIVE_MAX_INDEX;
    #[cfg(all(feature="qemu-virtio-gpu-desktop-scanout-smoke",
              not(feature="qemu-virtio-gpu-damage-live-smoke")))]
    let max_index=resource::DESKTOP_MAX_INDEX;
    #[cfg(not(feature="qemu-virtio-gpu-desktop-scanout-smoke"))]
    let max_index=resource::PROBE_MAX_INDEX;
    if let Err(e)=resource::validate_completion_upto(
        next_idx,max_index,idx,head,len,&response,request_fence
    ) {
        serial::write_fmt(format_args!(
            "WOLFOS_VIRTIO_GPU_RESOURCE2D_FAIL command_idx={next_idx} used={idx} head={head} len={len} response={e:?}\n"
        ));
        return Err("completion");
    }
    Ok(())
}

#[cfg(feature="qemu-virtio-gpu-transfer2d-smoke")]
#[cfg(not(feature = "qemu-virtio-gpu-desktop-scanout-smoke"))]
#[cfg(any(
    test,
    all(
        feature = "qemu-virtio-gpu-display-info-smoke",
        not(feature = "qemu-virtio-gpu-desktop-scanout-smoke"),
    ),
))]
fn verify_transfer_pattern(vas:&[u64;FRAMES])->Result<(),&'static str>{
    for page in 0..transfer::BACKING_PAGES{
        let ptr=vas[5+page] as *const u8;
        for at in 0..transfer::PAGE_BYTES{
            let expected=transfer::pattern_byte(page,at).map_err(|_|"pattern_contract")?;
            if unsafe{ptr.add(at).read_volatile()}!=expected{
                return Err("backing_pattern_corrupted");
            }
        }
    }
    Ok(())
}
#[cfg(feature="qemu-virtio-gpu-transfer2d-smoke")]
#[cfg(not(feature = "qemu-virtio-gpu-desktop-scanout-smoke"))]
#[cfg(any(
    test,
    all(
        feature = "qemu-virtio-gpu-display-info-smoke",
        not(feature = "qemu-virtio-gpu-desktop-scanout-smoke"),
    ),
))]
fn paint_transfer_pattern(vas:&[u64;FRAMES])->Result<(),&'static str>{
    for page in 0..transfer::BACKING_PAGES{
        let ptr=vas[5+page] as *mut u8;
        for at in 0..transfer::PAGE_BYTES{
            let value=transfer::pattern_byte(page,at).map_err(|_|"pattern_contract")?;
            unsafe{ptr.add(at).write_volatile(value);}
        }
    }
    fence(Ordering::SeqCst);
    verify_transfer_pattern(vas)
}

#[cfg(feature="qemu-virtio-gpu-scanout-live-smoke")]
fn await_host_capture(stage:&str,ack:u8)->Result<(),&'static str>{
    serial::write_fmt(format_args!(
        "WOLFOS_VIRTIO_GPU_SCANOUT_CAPTURE stage={stage}\n"
    ));
    // The external QEMU-only QMP screendump gate must release this wait
    // with exactly one stage token. No timer-based screenshot guessing.
    for _ in 0..600_000_000u32{
        if let Some(got)=serial::read_byte_nonblocking(){
            if got==ack{return Ok(());}
            return Err("unexpected_capture_ack");
        }
        core::hint::spin_loop();
    }
    Err("capture_timeout")
}

#[cfg(feature="qemu-virtio-gpu-native-rollback-smoke")]
const ACTIVE_NONCE:u64=0x574f_4154_0001;
#[cfg(feature="qemu-virtio-gpu-native-rollback-smoke")]
const REDUCED_NONCE:u64=0x574f_4152_0002;
#[cfg(feature="qemu-virtio-gpu-native-rollback-smoke")]
const REEXPANDED_NONCE:u64=0x574f_4158_0003;

/// The driver's own digest of the exact pixels it placed in the resource.
/// Both sides compute the same FNV-1a over canonical RGB, so a corrupted
/// transfer, wrong stride or swapped channel order cannot match.
#[cfg(feature="qemu-virtio-gpu-native-rollback-smoke")]
fn source_digest(width:u32,height:u32)->Result<u32,&'static str>{
    use wolfos_model::display_mode_catalog::rgb_digest;
    let byte=|index:usize|->Result<u8,&'static str>{
        let page=index/transfer::PAGE_BYTES;
        if page>=transfer::BACKING_PAGES{return Err("source_index");}
        transfer::pattern_byte(page,index%transfer::PAGE_BYTES)
            .map_err(|_|"pattern_contract")
    };
    // Validate every index up front: the digest must never be computed over a
    // substituted value, so the host comparison stays meaningful.
    for y in 0..height{
        for x in 0..width{
            let base=(y as usize*64+x as usize)*4;
            for channel in 0..3{byte(base+channel)?;}
        }
    }
    Ok(rgb_digest(width,height,&|x,y|{
        let base=(y as usize*64+x as usize)*4;
        [byte(base+2).unwrap_or(0),byte(base+1).unwrap_or(0),byte(base).unwrap_or(0)]
    }))
}

/// Challenge the QEMU host to prove what it actually displayed. Prints the
/// nonce and source digest, then accepts exactly one reply line bound to this
/// stage. No reply, a replayed nonce, a resized scanout or a differing digest
/// all fail closed and leave the catalog without host-verified evidence.
#[cfg(any(feature="qemu-virtio-gpu-native-rollback-smoke",
          feature="qemu-virtio-gpu-desktop-scanout-smoke"))]
/// Discards whatever the peer already sent but nobody asked for, up to a bound.
///
/// A user can confirm after the window closed, and that line lands in the
/// receive buffer long after the driver stopped waiting for it. Treating it as
/// the answer to the next challenge would let a late click be mistaken for a
/// fresh attestation, so stale whole lines are dropped before a new challenge
/// is issued. Only already-buffered data is touched: the read is non-blocking,
/// so this can never stall waiting for a peer.
fn drain_stale_input()->usize{
    let mut dropped=0usize;
    let mut bytes=0usize;
    while bytes<4096{
        match serial::read_byte_nonblocking(){
            Some(byte)=>{
                let _=byte;
                bytes+=1;
                if byte==b'\n'{dropped+=1;}
            }
            None=>break,
        }
    }
    dropped
}

/// Gives the display one refresh interval to show what was just flushed.
///
/// Asking a peer to screenshot a frame the console has not picked up yet would
/// grade timing rather than pixels. This only works with a validated clock; the
/// wait is measured on that clock and is never a spin-count stand-in.
#[cfg(feature="qemu-virtio-gpu-desktop-scanout-smoke")]
const DISPLAY_SETTLE_MS:u64=40;

#[cfg(feature="qemu-virtio-gpu-desktop-scanout-smoke")]
fn settle_display(){
    let Some(period_fs)=crate::hpet_clock::period_fs() else{return;};
    let Some(start)=crate::hpet_clock::counter() else{return;};
    let mut spins=0u32;
    loop{
        if spins%1024==0{
            match crate::hpet_clock::counter(){
                Some(now)=>{
                    if crate::hpet_clock::deadline_reached(
                        start,now,period_fs,DISPLAY_SETTLE_MS
                    ){return;}
                }
                None=>return,
            }
        }
        spins=spins.wrapping_add(1);
        core::hint::spin_loop();
    }
}

#[cfg(any(feature="qemu-virtio-gpu-native-rollback-smoke",
          feature="qemu-virtio-gpu-desktop-scanout-smoke"))]
fn await_host_attestation(
    token:u8,nonce:u64,width:u32,height:u32,digest:u32,
)->Result<wolfos_model::display_mode_catalog::Attestation,&'static str>{
    #[cfg(feature="qemu-virtio-gpu-desktop-scanout-smoke")]
    settle_display();
    let stale=drain_stale_input();
    if stale>0{
        serial::write_fmt(format_args!(
            "WOLFOS_GPU_STALE_REPLY_DROPPED lines={} before_stage_token={}\n",
            stale,token as char
        ));
    }
    use wolfos_model::display_mode_catalog::{
        StageChallenge,MAX_REPLY_BYTES,decode_attestation_reply,
    };
    let challenge=StageChallenge::new(token,nonce,width,height,digest)
        .map_err(|_|"attest_challenge")?;
    serial::write_fmt(format_args!(
        "WOLFOS_GPU_STAGE_ATTEST stage={} geometry={}x{} nonce={:016x} source_digest={:08x}\n",
        challenge.stage_label(),width,height,nonce,digest
    ));
    let mut late=0u32;
    loop{
        let mut line=[0u8;MAX_REPLY_BYTES+1];
        let mut len=0usize;
        for _ in 0..600_000_000u32{
            if let Some(byte)=serial::read_byte_nonblocking(){
                if len==line.len(){return Err("attest_reply_too_long");}
                line[len]=byte;
                len+=1;
                if byte==b'\n'{break;}
                continue;
            }
            core::hint::spin_loop();
        }
        // A verdict line that shows up after the window closed is a late
        // decision, not evidence about pixels; it must not be mistaken for the
        // attestation this stage is waiting for.
        if len>1&&wolfos_model::display_mode_catalog::is_elapsed_verdict_line(&line[..len])&&late<MAX_LATE_VERDICTS{
            late+=1;
            serial::write_fmt(format_args!(
                "WOLFOS_GPU_STALE_REPLY_DROPPED lines={} late_verdict=1 before_stage_token={}\n",
                late,token as char
            ));
            continue;
        }
        // Stage nonces only ever grow, so a reply that names an older one was
        // produced for a stage that no longer exists and cannot answer this one.
        if replies_to_older_stage(&line[..len],nonce)&&late<MAX_LATE_VERDICTS{
            late+=1;
            serial::write_fmt(format_args!(
                "WOLFOS_GPU_STALE_REPLY_DROPPED lines={} late_stage=1 before_stage_token={}\n",
                late,token as char
            ));
            continue;
        }
        match decode_attestation_reply(&line[..len],challenge){
            Ok(attestation)=>return Ok(attestation),
            Err(e)=>{
                serial::write_fmt(format_args!(
                    "WOLFOS_GPU_ATTEST_FAIL stage={} reason={} bytes={} source_digest={:08x}\n",
                    challenge.stage_label(),e.label(),len,digest
                ));
                return Err("attest_reply");
            }
        }
    }
}

/// How many late decision lines may be skipped before giving up.
#[cfg(any(
    test,
    feature = "qemu-virtio-gpu-desktop-scanout-smoke",
    feature = "qemu-virtio-gpu-native-rollback-smoke",
))]
const MAX_LATE_VERDICTS:u32=4;

/// Reads the nonce field of a reply line without accepting or rejecting it.
#[cfg(any(
    test,
    feature = "qemu-virtio-gpu-desktop-scanout-smoke",
    feature = "qemu-virtio-gpu-native-rollback-smoke",
))]
fn reply_nonce(line:&[u8])->Option<u64>{
    let line=match line.last(){
        Some(b'\n')=>&line[..line.len()-1],
        _=>line,
    };
    let line=match line.last(){
        Some(b'\r')=>&line[..line.len()-1],
        _=>line,
    };
    let mut fields=line.split(|b|*b==b' ');
    let token=fields.next()?;
    fields.next()?;
    let nonce=fields.next()?;
    if token.len()!=1||!token[0].is_ascii_uppercase()||nonce.len()!=16{
        return None;
    }
    let mut value=0u64;
    for byte in nonce.iter().copied(){
        let digit=match byte{
            b'0'..=b'9'=>(byte-b'0')as u64,
            b'a'..=b'f'=>(byte-b'a')as u64+10,
            b'A'..=b'F'=>(byte-b'A')as u64+10,
            _=>return None,
        };
        value=value.checked_mul(16)?.checked_add(digit)?;
    }
    (value!=0).then_some(value)
}

#[cfg(any(
    test,
    feature = "qemu-virtio-gpu-desktop-scanout-smoke",
    feature = "qemu-virtio-gpu-native-rollback-smoke",
))]
fn replies_to_older_stage(line:&[u8],nonce:u64)->bool{
    matches!(reply_nonce(line),Some(got) if got<nonce)
}

#[cfg(feature="qemu-virtio-gpu-desktop-scanout-smoke")]
const DESKTOP_NONCE:u64=0x574f_4445_534b_0004;
#[cfg(feature="qemu-virtio-gpu-desktop-scanout-smoke")]
const REDUCED_STAGE_NONCE:u64=0x574f_4445_534b_0005;
#[cfg(feature="qemu-virtio-gpu-desktop-scanout-smoke")]
const APPLIED_STAGE_NONCE:u64=0x574f_4445_534b_0006;
#[cfg(feature="qemu-virtio-gpu-desktop-scanout-smoke")]
const ROLLBACK_STAGE_NONCE:u64=0x574f_4445_534b_0007;
/// Connector generation for the desktop catalog proof. One synthetic
/// generation: this driver performs no hotplug re-read yet, so a stale
/// generation must never be treated as current.
#[cfg(feature="qemu-virtio-gpu-desktop-scanout-smoke")]
const DESKTOP_GENERATION:u64=1;
/// Transaction token for the one real mode change of this scenario.
#[cfg(feature="qemu-virtio-gpu-desktop-scanout-smoke")]
const TX_TOKEN:u64=0x574f_4c46_5458_0001;
#[cfg(feature="qemu-virtio-gpu-desktop-scanout-smoke")]
const TX_FENCE_BASE:u64=0x574f_4c46_5458_0100;
#[cfg(feature="qemu-virtio-gpu-desktop-scanout-smoke")]
const TX_SET_FENCE:u64=0x574f_4c46_5458_0200;
#[cfg(feature="qemu-virtio-gpu-desktop-scanout-smoke")]
const TX_FLUSH_FENCE:u64=0x574f_4c46_5458_0201;
#[cfg(feature="qemu-virtio-gpu-desktop-scanout-smoke")]
const TX_READBACK_FENCE:u64=0x574f_4c46_5458_0202;

/// The two real frames this driver can present from the same resource.
#[cfg(feature="qemu-virtio-gpu-desktop-scanout-smoke")]
#[derive(Clone,Copy,PartialEq,Eq)]
enum Image{Desktop,Reduced}

#[cfg(feature="qemu-virtio-gpu-desktop-scanout-smoke")]
impl Image{
    const fn height(self)->u32{
        match self{Self::Desktop=>wolfos_model::virtio_gpu_desktop_wire::HEIGHT,
                   Self::Reduced=>wolfos_model::virtio_gpu_desktop_wire::ALT_HEIGHT}
    }
    #[cfg(any(
        test,
        all(
            feature = "qemu-virtio-gpu-display-info-smoke",
            not(feature = "qemu-virtio-gpu-desktop-scanout-smoke"),
        ),
    ))]
    const fn bands(self)->usize{
        match self{Self::Desktop=>wolfos_model::virtio_gpu_desktop_wire::BANDS,
                   Self::Reduced=>wolfos_model::virtio_gpu_desktop_wire::ALT_BANDS}
    }
    fn rgb(self,x:u32,y:u32)->[u8;3]{
        use wolfos_model::virtio_gpu_desktop_wire as desk;
        match self{Self::Desktop=>desk::pixel_rgb(x,y),
                   Self::Reduced=>desk::alt_pixel_rgb(x,y)}
    }
    fn word(self,x:u32,y:u32)->u32{
        use wolfos_model::virtio_gpu_desktop_wire as desk;
        match self{Self::Desktop=>desk::pixel_word(x,y),
                   Self::Reduced=>desk::alt_pixel_word(x,y)}
    }
}

/// Paint `image` into the real Limine framebuffer, copy exactly the scanlines
/// it owns into the exclusively owned backing pages, and return the digest of
/// the bytes the device will really read. The digest is also compared with the
/// intended image, so a copy bug cannot become a self-consistent wrong frame.
#[cfg(feature="qemu-virtio-gpu-desktop-scanout-smoke")]
fn stage_image(
    fb:&wolfos_model::virtio_gpu_desktop_wire::Framebuffer,vas:&[u64;FRAMES],image:Image,
)->Result<u32,&'static str>{
    use wolfos_model::virtio_gpu_desktop_wire as desk;
    let height=image.height();
    let base=fb.address as *mut u8;
    for y in 0..height{
        let row=fb.pitch as usize*(y as usize);
        for x in 0..desk::WIDTH{
            // SAFETY: supported() proved a 4-aligned 32-bpp 1024x768
            // framebuffer whose pitch covers every written row inside the
            // validated mapped extent.
            unsafe{base.add(row+x as usize*4).cast::<u32>().write_volatile(image.word(x,y));}
        }
    }
    fence(Ordering::SeqCst);
    for y in 0..height as usize{
        let src=unsafe{base.add(fb.pitch as usize*y)};
        let dst=vas[5+y] as *mut u8;
        for at in 0..desk::ROW_BYTES{
            let byte=unsafe{src.add(at).read_volatile()};
            unsafe{dst.add(at).write_volatile(byte);}
        }
    }
    fence(Ordering::SeqCst);
    let digest=page_digest(vas,height);
    if digest!=wolfos_model::display_mode_catalog::rgb_digest(
        desk::WIDTH,height,&|x,y| image.rgb(x,y)
    ){
        return Err("framebuffer_copy_mismatch");
    }
    Ok(digest)
}

/// Digest of the first `height` backing rows, read back from the pages the
/// device will read. Row stride is one page, so row y lives in page y.
#[cfg(feature="qemu-virtio-gpu-desktop-scanout-smoke")]
fn page_digest(vas:&[u64;FRAMES],height:u32)->u32{
    use wolfos_model::virtio_gpu_desktop_wire as desk;
    wolfos_model::display_mode_catalog::rgb_digest(
        desk::WIDTH,height,
        &|x,y|{
            let page=vas[5+y as usize] as *const u8;
            let at=x as usize*4;
            // SAFETY: page y is one exclusively owned 4 KiB backing frame and
            // x*4+2 stays inside its 4096-byte row.
            unsafe{
                [page.add(at+2).read_volatile(),page.add(at+1).read_volatile(),
                 page.add(at).read_volatile()]
            }
        },
    )
}

/// Upload the leading `bands` bands of `image`, each in its own fenced
/// transfer. Returns the next free control-queue index.
#[cfg(feature="qemu-virtio-gpu-desktop-scanout-smoke")]
fn upload_bands(
    vas:&[u64;FRAMES],frames:&[u64;FRAMES],notify_port:u64,selected:u16,
    first:u16,bands:usize,image:Image,fence_base:u64,
)->Result<u16,&'static str>{
    use wolfos_model::virtio_gpu_desktop_wire as desk;
    let mut next=first;
    for band in 0..bands{
        let request_fence=fence_base+band as u64;
        let command=match image{
            Image::Desktop=>desk::transfer(band,request_fence),
            Image::Reduced=>desk::alt_transfer(band,request_fence),
        }.map_err(|_|"transfer_wire")?;
        send_resource_command(vas,frames,notify_port,selected,next,&command,request_fence)?;
        next+=1;
    }
    Ok(next)
}


#[cfg(feature="qemu-virtio-gpu-damage-live-smoke")]
fn paint_partial_damage(
    fb:&wolfos_model::virtio_gpu_desktop_wire::Framebuffer,
    vas:&[u64;FRAMES],
    rect:wolfos_model::virtio_gpu_desktop_wire::damage::Rect,
    altered:bool,
)->Result<(),&'static str>{
    use wolfos_model::virtio_gpu_desktop_wire as desk;
    fb.supported().map_err(|_|"damage_framebuffer")?;
    // A partial change MUST retain the full 4096-byte row stride. Do not
    // repaint the rest of the row, any other backing page, or another frame.
    for y in rect.y..rect.y+rect.height{
        let fb_row=fb.pitch as usize*y as usize;
        let guest_row=vas[5+y as usize] as *mut u8;
        for x in rect.x..rect.x+rect.width{
            let at=x as usize*4;
            let word=desk::pixel_word(x,y)^if altered{0x00ff_ffff}else{0};
            unsafe{
                (fb.address as *mut u8).add(fb_row+at)
                    .cast::<u32>().write_volatile(word);
                guest_row.add(at).cast::<u32>().write_volatile(word);
            }
        }
    }
    fence(Ordering::SeqCst);
    // Read back precisely the changed backing rectangle before the device
    // consumes it; the host independently verifies EVERY screen pixel.
    for y in rect.y..rect.y+rect.height{
        let ptr=vas[5+y as usize] as *const u8;
        for x in rect.x..rect.x+rect.width{
            let word=desk::pixel_word(x,y)^if altered{0x00ff_ffff}else{0};
            if unsafe{ptr.add(x as usize*4).cast::<u32>().read_volatile()}!=word{
                return Err("damage_backing_mismatch");
            }
        }
    }
    Ok(())
}

/// Independently fence the transfer and matching flush. A lost completion
/// cannot clear pending damage and therefore cannot authorize resource reuse.
#[cfg(feature="qemu-virtio-gpu-damage-live-smoke")]
fn commit_partial_damage(
    tracker:&mut wolfos_model::virtio_gpu_desktop_wire::damage::DamageTracker,
    rect:wolfos_model::virtio_gpu_desktop_wire::damage::Rect,
    vas:&[u64;FRAMES],frames:&[u64;FRAMES],notify_port:u64,selected:u16,
    first:u16,transfer_fence:u64,flush_fence:u64,
)->Result<u16,&'static str>{
    tracker.mark(rect).map_err(|_|"damage_mark")?;
    let batch=tracker.begin(transfer_fence,flush_fence)
        .map_err(|_|"damage_begin")?;
    send_resource_command(vas,frames,notify_port,selected,first,
        &batch.transfer,batch.transfer_fence)?;
    tracker.ack_transfer(batch.transfer_fence)
        .map_err(|_|"damage_transfer_ack")?;
    send_resource_command(vas,frames,notify_port,selected,first+1,
        &batch.flush,batch.flush_fence)?;
    tracker.ack_flush(batch.flush_fence)
        .map_err(|_|"damage_flush_ack")?;
    if tracker.must_keep_resource_pinned()||tracker.pending().is_some(){
        return Err("damage_unsettled");
    }
    Ok(first+2)
}

/// Flush an ordered, disjoint queue, never a single bounding rectangle.
/// Every request must finish its real fenced controlq completion before its
/// corresponding rectangle is retired. No memory is released here.
#[cfg(feature="qemu-virtio-gpu-two-dirty-rects-smoke")]
fn submit_two_dirty_regions(
    vas:&[u64;FRAMES],frames:&[u64;FRAMES],notify_port:u64,selected:u16,
    mut next:u16,first:wolfos_model::virtio_gpu_desktop_wire::damage::Rect,
    second:wolfos_model::virtio_gpu_desktop_wire::damage::Rect,
    fence_base:u64,
)->Result<u16,&'static str>{
    use wolfos_model::virtio_gpu_desktop_wire::damage::DamageQueue;
    let mut queue=DamageQueue::<2>::new();
    queue.push(first).map_err(|_|"multi_queue_first")?;
    queue.push(second).map_err(|_|"multi_queue_second")?;
    for region in 0..2u64{
        let batch=queue.begin(fence_base+region*2+1,fence_base+region*2+2)
            .map_err(|_|"multi_begin")?;
        send_resource_command(vas,frames,notify_port,selected,next,
            &batch.transfer,batch.transfer_fence)?;
        queue.ack_transfer(batch.transfer_fence).map_err(|_|"multi_transfer_ack")?;
        next+=1;
        send_resource_command(vas,frames,notify_port,selected,next,
            &batch.flush,batch.flush_fence)?;
        queue.ack_flush(batch.flush_fence).map_err(|_|"multi_flush_ack")?;
        next+=1;
    }
    if queue.count()!=0||queue.must_keep_resource_pinned(){
        return Err("multi_unsettled");
    }
    Ok(next)
}

/// Paint a clipped opaque surface with one deterministic color mask.
/// The row stride always remains the full 1024x768 backing resource.
/// A 32-bit pixel is never read-modify-written from host VGA state.
#[cfg(feature="qemu-virtio-gpu-opaque-occlusion-smoke")]
fn paint_opaque_region(
    fb:&wolfos_model::virtio_gpu_desktop_wire::Framebuffer,
    vas:&[u64;FRAMES],
    rect:wolfos_model::virtio_gpu_desktop_wire::damage::Rect,
    rgb_mask:u32,
)->Result<(),&'static str>{
    use wolfos_model::virtio_gpu_desktop_wire as desk;
    fb.supported().map_err(|_|"occlusion_framebuffer")?;
    for y in rect.y..rect.y+rect.height{
        let row=vas[5+y as usize] as *mut u8;
        for x in rect.x..rect.x+rect.width{
            let word=desk::pixel_word(x,y)^rgb_mask;
            unsafe{
                (fb.address as *mut u8).add(fb.pitch as usize*y as usize+x as usize*4)
                    .cast::<u32>().write_volatile(word);
                row.add(x as usize*4).cast::<u32>().write_volatile(word);
            }
        }
    }
    fence(Ordering::SeqCst);
    for y in rect.y..rect.y+rect.height{
        let row=vas[5+y as usize] as *const u8;
        for x in rect.x..rect.x+rect.width{
            let expected=desk::pixel_word(x,y)^rgb_mask;
            if unsafe{row.add(x as usize*4).cast::<u32>().read_volatile()}!=expected{
                return Err("occlusion_backing_mismatch");
            }
        }
    }
    Ok(())
}

/// One rectangle, two independently verified GPU command completions.
/// The dirty data stays pinned until both acknowledgements succeed.
#[cfg(feature="qemu-virtio-gpu-opaque-occlusion-smoke")]
fn submit_opaque_dirty(
    vas:&[u64;FRAMES],frames:&[u64;FRAMES],notify_port:u64,selected:u16,
    next:u16,rect:wolfos_model::virtio_gpu_desktop_wire::damage::Rect,base:u64,
)->Result<u16,&'static str>{
    let mut damage=wolfos_model::virtio_gpu_desktop_wire::damage::DamageTracker::new();
    commit_partial_damage(&mut damage,rect,vas,frames,notify_port,
                          selected,next,base+1,base+2)
}

/// A fresh GET_DISPLAY_INFO after a switch: the device's own statement about
/// the scanout rectangle it now has configured. Fence-bound to this exact
/// request, so an older completion cannot be mistaken for the readback.
#[cfg(feature="qemu-virtio-gpu-desktop-scanout-smoke")]
fn query_display_now(
    vas:&[u64;FRAMES],frames:&[u64;FRAMES],notify_port:u64,selected:u16,index:u16,
)->Result<display::DisplayOne,&'static str>{
    let request_ptr=vas[3] as *mut u8;
    let response_ptr=vas[4] as *mut u8;
    // SAFETY: both pages are exclusively owned and the previous DMA completed
    // before these writes (each send polled its own used index).
    unsafe{
        core::ptr::write_bytes(response_ptr,0,edid::RESPONSE_LEN);
        core::ptr::write_bytes(request_ptr,0,queue::PAGE_BYTES as usize);
        (request_ptr as *mut u32).write_volatile(
            display::CMD_GET_DISPLAY_INFO.to_le()
        );
        (request_ptr.add(4) as *mut u32).write_volatile(
            wolfos_model::virtio_gpu_desktop_wire::FLAG_FENCE.to_le());
        (request_ptr.add(8) as *mut u64).write_volatile(TX_READBACK_FENCE.to_le());
        let desc=vas[0] as *mut Desc;
        desc.write_volatile(Desc{
            addr:frames[3].to_le(),len:(display::REQUEST_BYTES as u32).to_le(),
            flags:1u16.to_le(),next:1u16.to_le(),
        });
        desc.add(1).write_volatile(Desc{
            addr:frames[4].to_le(),len:(display::RESPONSE_BYTES as u32).to_le(),
            flags:2u16.to_le(),next:0,
        });
        let slot=resource::ring_slot(index,selected).map_err(|_|"queue_slot")?;
        ((vas[1]+4+u64::from(slot)*2)as *mut u16).write_volatile(0u16.to_le());
    }
    fence(Ordering::SeqCst);
    unsafe{((vas[1]+2)as *mut u16).write_volatile(index.to_le());}
    fence(Ordering::SeqCst);
    unsafe{(notify_port as *mut u16).write_volatile(0u16.to_le());}
    for _ in 0..2_000_000u32{
        if u16::from_le(unsafe{
            ((vas[2]+2)as *const u16).read_volatile()
        })>=index{break;}
        core::hint::spin_loop();
    }
    fence(Ordering::SeqCst);
    let used_index=u16::from_le(unsafe{((vas[2]+2)as *const u16).read_volatile()});
    let slot=resource::ring_slot(index,selected).map_err(|_|"queue_slot")?;
    let used=vas[2]+4+u64::from(slot)*8;
    let head=u32::from_le(unsafe{(used as *const u32).read_volatile()});
    let len=u32::from_le(unsafe{((used+4)as *const u32).read_volatile()});
    let mut response=[0u8;display::RESPONSE_BYTES];
    if used_index==index{
        for (i,b)in response.iter_mut().enumerate(){
            *b=unsafe{response_ptr.add(i).read_volatile()};
        }
    }
    // All-scanout validation: a malformed later scanout refuses the
    // readback instead of letting scanout 0 pass on a partially
    // trusted response. The caller still consumes scanout 0.
    display::validate_index_fenced_all(
        index,selected,used_index,head,len,&response,TX_READBACK_FENCE
    ).map(|all|all.primary()).map_err(|_|"display_readback")
}

/// The host's answer for the applied-mode stage: the elapsed time the window is
/// graded against, plus -- only inside the window -- the attestation itself.
/// The guest never invents the elapsed number.
#[cfg(feature="qemu-virtio-gpu-desktop-scanout-smoke")]
use wolfos_model::display_mode_catalog::Attestation;

/// Who measured the elapsed time that ended the window. A deadline the peer
/// alone measures is not a deadline, so this is carried in the evidence.
#[cfg(feature="qemu-virtio-gpu-desktop-scanout-smoke")]
#[derive(Clone,Copy,PartialEq,Eq)]
enum ExpiredBy{Host,Guest}

#[cfg(feature="qemu-virtio-gpu-desktop-scanout-smoke")]
impl ExpiredBy{
    fn label(self)->&'static str{
        match self{ExpiredBy::Host=>"host",ExpiredBy::Guest=>"guest"}
    }
}

#[cfg(feature="qemu-virtio-gpu-desktop-scanout-smoke")]
enum StageVerdict{
    InsideWindow(Attestation),
    Expired{elapsed_ms:u64,by:ExpiredBy},
}

#[cfg(feature="qemu-virtio-gpu-desktop-scanout-smoke")]
enum ReplyFail{Timeout,TooLong,Deadline(u64)}

/// Reads one reply line. When the guest owns a device clock the read is bounded
/// by that clock, so a peer that simply goes silent cannot keep the guest in a
/// half-applied mode: the guest ends the window itself and reports how long it
/// really waited.
#[cfg(feature="qemu-virtio-gpu-desktop-scanout-smoke")]
fn read_reply_until(
    capture:&mut [u8],start:Option<(u64,u32)>,window_ms:u64,
)->Result<usize,ReplyFail>{
    let mut len=0usize;
    let mut spins=0u32;
    for _ in 0..600_000_000u32{
        if let Some(byte)=serial::read_byte_nonblocking(){
            if len==capture.len(){return Err(ReplyFail::TooLong);}
            capture[len]=byte;
            len+=1;
            if byte==b'\n'{return Ok(len);}
            continue;
        }
        spins+=1;
        if spins%4096==0{
            if let Some((start,period_fs))=start{
                if let Some(now)=crate::hpet_clock::counter(){
                    if crate::hpet_clock::deadline_reached(
                        start,now,period_fs,window_ms
                    ){
                        return Err(ReplyFail::Deadline(
                            crate::hpet_clock::elapsed_ms(start,now,period_fs)
                        ));
                    }
                }
            }
        }
        core::hint::spin_loop();
    }
    Err(ReplyFail::Timeout)
}

#[cfg(not(feature="qemu-virtio-gpu-desktop-scanout-smoke"))]
#[cfg(any(test, feature = "qemu-virtio-gpu-desktop-scanout-smoke"))]
fn read_reply(capture:&mut [u8])->Result<usize,&'static str>{
    let mut len=0usize;
    for _ in 0..600_000_000u32{
        if let Some(byte)=serial::read_byte_nonblocking(){
            if len==capture.len(){return Err("attest_reply_too_long");}
            capture[len]=byte;
            len+=1;
            if byte==b'\n'{return Ok(len);}
            continue;
        }
        core::hint::spin_loop();
    }
    Err("attest_timeout")
}

/// Prints the applied-mode challenge and accepts the host's verdict:
/// `"X <elapsed_ms>"` means the user confirmed at that real elapsed time and
/// the ordinary nonce-bound attestation follows; `"E <elapsed_ms>"` means the
/// user did not confirm, and the state machine still grades the elapsed time,
/// so an early expiry claim is refused rather than obeyed.
#[cfg(feature="qemu-virtio-gpu-desktop-scanout-smoke")]
fn await_stage_verdict(
    token:u8,nonce:u64,width:u32,height:u32,digest:u32,
)->Result<StageVerdict,&'static str>{
    use wolfos_model::display_mode_catalog::{
        StageChallenge,MAX_REPLY_BYTES,decode_attestation_reply,CONFIRM_WINDOW_MS,
    };
    let challenge=StageChallenge::new(token,nonce,width,height,digest)
        .map_err(|_|"attest_challenge")?;
    serial::write_fmt(format_args!(
        "WOLFOS_GPU_STAGE_ATTEST stage={} geometry={}x{} nonce={:016x} source_digest={:08x}\n",
        challenge.stage_label(),width,height,nonce,digest
    ));
    // The deadline belongs to the guest: it is checked against the validated
    // device clock, never against the peer's own claim about elapsed time.
    let start=match (crate::hpet_clock::present(),crate::hpet_clock::counter()){
        (true,Some(counter))=>crate::hpet_clock::period_fs().map(|p|(counter,p)),
        _=>None,
    };
    let mut line=[0u8;MAX_REPLY_BYTES+1];
    let len=match read_reply_until(&mut line,start,CONFIRM_WINDOW_MS){
        Ok(len)=>len,
        Err(ReplyFail::Deadline(elapsed))=>{
            return Ok(StageVerdict::Expired{elapsed_ms:elapsed,by:ExpiredBy::Guest});
        }
        Err(ReplyFail::TooLong)=>return Err("attest_reply_too_long"),
        Err(ReplyFail::Timeout)=>return Err("attest_timeout"),
    };
    let verdict=line[..len].split(|b|*b==b'\n').next().unwrap_or(&[]);
    let verdict=verdict.strip_suffix(b"\r").unwrap_or(verdict);
    let mut fields=verdict.split(|b|*b==b' ');
    let kind=fields.next().ok_or("verdict_token")?;
    let confirmed=match kind{
        b"X"=>true,
        b"E"=>false,
        _=>return Err("verdict_token"),
    };
    let elapsed=fields.next().ok_or("verdict_missing")?;
    if fields.next().is_some(){return Err("verdict_extra_field");}
    if elapsed.is_empty()||elapsed.len()>12{return Err("verdict_malformed");}
    let mut elapsed_ms=0u64;
    for byte in elapsed.iter().copied(){
        if !byte.is_ascii_digit(){return Err("verdict_malformed");}
        elapsed_ms=elapsed_ms*10+u64::from(byte-b'0');
    }
    // The host says what happened; the state machine still decides whether that
    // verdict is legal for this window.
    if !confirmed||elapsed_ms>=CONFIRM_WINDOW_MS{
        return Ok(StageVerdict::Expired{elapsed_ms,by:ExpiredBy::Host});
    }
    let len=match read_reply_until(&mut line,start,CONFIRM_WINDOW_MS){
        Ok(len)=>len,
        Err(ReplyFail::Deadline(elapsed))=>{
            return Ok(StageVerdict::Expired{elapsed_ms:elapsed,by:ExpiredBy::Guest});
        }
        Err(ReplyFail::TooLong)=>return Err("attest_reply_too_long"),
        Err(ReplyFail::Timeout)=>return Err("attest_timeout"),
    };
    match decode_attestation_reply(&line[..len],challenge){
        Ok(attestation)=>Ok(StageVerdict::InsideWindow(attestation)),
        Err(e)=>{
            serial::write_fmt(format_args!(
                "WOLFOS_GPU_ATTEST_FAIL stage={} reason={} bytes={} source_digest={:08x}\n",
                challenge.stage_label(),e.label(),len,digest
            ));
            Err("attest_reply")
        }
    }
}

/// What the desktop stage really proved, for the caller's serial evidence.
#[cfg(feature="qemu-virtio-gpu-desktop-scanout-smoke")]
pub(crate) struct DesktopEvidence{
    pub entries:usize,
    pub selectable:usize,
    pub device_reported:usize,
    pub device_claim:&'static str,
    pub device_width:u32,
    pub device_height:u32,
    pub edid_millihz:u32,
    pub automatic_width:u32,
    pub automatic_height:u32,
    pub second_width:u32,
    pub second_height:u32,
    pub refresh:&'static str,
    pub captures:u32,
    pub backing_entries:usize,
    pub used_idx:u16,
    pub tx_state:&'static str,
    pub tx_outcome:&'static str,
    pub tx_from_width:u32,
    pub tx_from_height:u32,
    pub tx_to_width:u32,
    pub tx_to_height:u32,
    pub tx_deadline_ms:u64,
    pub tx_elapsed_ms:u64,
    pub tx_verdict_source:&'static str,
    pub tx_readback:&'static str,
    pub tx_restore:&'static str,
}

/// Present the kernel's REAL 1024x768 Limine framebuffer as the native scanout
/// resource, discover a second real geometry (1024x384) from the same resource
/// and then run ONE transactional mode change back to the desktop mode: plan,
/// apply, device readback, host-attested confirmation, or -- when the host
/// reports the window elapsed -- a verified rollback.
///
/// The host must answer every stage with a nonce-bound digest computed from a
/// real screenshot; the driver never grades itself.
#[cfg(feature="qemu-virtio-gpu-desktop-scanout-smoke")]
fn present_desktop(
    vas:&[u64;FRAMES],frames:&[u64;FRAMES],notify_port:u64,selected:u16,
    fb:&wolfos_model::virtio_gpu_desktop_wire::Framebuffer,facts:CatalogFacts,
)->Result<DesktopEvidence,&'static str>{
    use wolfos_model::virtio_gpu_desktop_wire as desk;
    use wolfos_model::display_mode_catalog::{ModeCatalog,ModeEntry,RefreshEvidence};
    use wolfos_model::display_mode_policy::{RefreshChoice,ResolutionChoice,UserChoice};
    use wolfos_model::display_mode_transaction::ModeChangeTransaction;
    const CREATE_FENCE:u64=0x574f_4c46_4444_4352;
    const ATTACH_FENCE:u64=0x574f_4c46_4444_4154;
    const SET_FENCE:u64=0x574f_4c46_4444_5343;
    const FLUSH_FENCE:u64=0x574f_4c46_4444_464c;
    const CLEAR_FENCE:u64=0x574f_4c46_4444_434c;
    const DETACH_FENCE:u64=0x574f_4c46_4444_4454;
    const UNREF_FENCE:u64=0x574f_4c46_4444_5552;
    const TRANSFER_BASE:u64=0x574f_4c46_4444_5400;
    fb.supported().map_err(|_|"framebuffer_layout")?;
    let mut fences=[0u64;7+desk::BANDS];
    fences[0]=CREATE_FENCE;fences[1]=ATTACH_FENCE;
    let mut index=0usize;
    while index<desk::BANDS{
        fences[2+index]=TRANSFER_BASE+index as u64;
        index+=1;
    }
    fences[2+desk::BANDS]=SET_FENCE;
    fences[3+desk::BANDS]=FLUSH_FENCE;
    fences[4+desk::BANDS]=CLEAR_FENCE;
    fences[5+desk::BANDS]=DETACH_FENCE;
    fences[6+desk::BANDS]=UNREF_FENCE;
    scanout::unique_fences(fences).map_err(|_|"desktop_fence_reused")?;
    // Every stage that the host had to answer with its own screenshot. Printed
    // as evidence, so a missing capture is visible instead of implied.
    let mut captures=0u32;
    // 1. Real desktop frame: paint VRAM, copy the rows into the backing pages
    //    and prove the copy is the intended image before any device sees it.
    let desktop_digest=stage_image(fb,vas,Image::Desktop)?;
    let create=desk::create(CREATE_FENCE).map_err(|_|"create_wire")?;
    send_resource_command(vas,frames,notify_port,selected,3,
        &create,CREATE_FENCE)?;
    let mut request=[0u8;desk::REQUEST_LIMIT];
    let plan=desk::attach(&frames[5..5+desk::PAGES],&mut request,ATTACH_FENCE)
        .map_err(|_|"attach_wire")?;
    send_resource_command(vas,frames,notify_port,selected,4,
        &request[..plan.len],ATTACH_FENCE)?;
    let mut next=upload_bands(vas,frames,notify_port,selected,5,
        desk::BANDS,Image::Desktop,TRANSFER_BASE)?;
    let set=desk::set_scanout(SET_FENCE).map_err(|_|"scanout_set_wire")?;
    send_resource_command(vas,frames,notify_port,selected,next,&set,SET_FENCE)?;
    next+=1;
    let flush=desk::flush(FLUSH_FENCE).map_err(|_|"scanout_flush_wire")?;
    send_resource_command(vas,frames,notify_port,selected,next,&flush,FLUSH_FENCE)?;
    next+=1;
    let desktop=await_host_attestation(
        b'P',DESKTOP_NONCE,desk::WIDTH,desk::HEIGHT,desktop_digest
    )?;
    captures+=1;
    if desktop.width()!=desk::WIDTH||desktop.height()!=desk::HEIGHT||
        desktop.nonce()!=DESKTOP_NONCE||desktop.digest()!=desktop_digest{
        return Err("attestation_binding");
    }
    #[cfg(feature="qemu-virtio-gpu-damage-live-smoke")]
    {
        // A true partial-width mutation of the *currently visible* resource.
        // The host checks all 786432 pixels of both screenshots, including
        // every pixel outside this 1024-pixel rectangle.
        let rect=desk::damage::Rect::checked(73,91,32,32)
            .map_err(|_|"damage_rectangle")?;
        let mut dirty=desk::damage::DamageTracker::new();
        paint_partial_damage(fb,vas,rect,true)?;
        next=commit_partial_damage(&mut dirty,rect,vas,frames,notify_port,
            selected,next,0x574f_444d_4700_0101,0x574f_444d_4700_0102)?;
        await_host_capture("damage",b'G')?;
        captures+=1;
        paint_partial_damage(fb,vas,rect,false)?;
        next=commit_partial_damage(&mut dirty,rect,vas,frames,notify_port,
            selected,next,0x574f_444d_4700_0201,0x574f_444d_4700_0202)?;
        await_host_capture("damage_restored",b'H')?;
        captures+=1;
        if page_digest(vas,desk::HEIGHT)!=desktop_digest{
            return Err("damage_restore_digest");
        }
        serial::write_line(
            "WOLFOS_VIRTIO_GPU_DAMAGE_LIVE_OK x=73 y=91 width=32 height=32 transfer_acks=2 flush_acks=2 capture_acks=2 host_pixel_authority=required outside_pixels=785408"
        );
    }
    #[cfg(feature="qemu-virtio-gpu-two-dirty-rects-smoke")]
    {
        // Two distant independently fenced rectangles. No full-width band,
        // union bounding box, extra SET_SCANOUT or reset is sent in this phase.
        let first=desk::damage::Rect::checked(11,19,16,16)
            .map_err(|_|"multi_rect_first")?;
        let second=desk::damage::Rect::checked(811,401,32,16)
            .map_err(|_|"multi_rect_second")?;
        if first.overlaps(second){return Err("multi_overlapping_regions");}
        paint_partial_damage(fb,vas,first,true)?;
        paint_partial_damage(fb,vas,second,true)?;
        next=submit_two_dirty_regions(vas,frames,notify_port,selected,next,
            first,second,0x574f_444d_4700_3000)?;
        await_host_capture("multi",b'M')?;
        captures+=1;
        paint_partial_damage(fb,vas,first,false)?;
        paint_partial_damage(fb,vas,second,false)?;
        next=submit_two_dirty_regions(vas,frames,notify_port,selected,next,
            first,second,0x574f_444d_4700_4000)?;
        await_host_capture("multi_restored",b'N')?;
        captures+=1;
        if page_digest(vas,desk::HEIGHT)!=desktop_digest{
            return Err("multi_restore_digest");
        }
        serial::write_line(
            "WOLFOS_VIRTIO_GPU_MULTI_DAMAGE_OK first=11,19,16,16 second=811,401,32,16 regions=2 pixels_changed=768 outside_pixels=785664 transfer_acks=4 flush_acks=4 capture_acks=2 no_bounding_transfer=1"
        );
    }
    #[cfg(feature="qemu-virtio-gpu-window-move-smoke")]
    {
        use desk::window_scene::{Scene, FIRST_ID};
        let old=desk::damage::Rect::checked(11,19,16,16)
            .map_err(|_|"window_old_rect")?;
        let fixed=desk::damage::Rect::checked(811,401,32,16)
            .map_err(|_|"window_fixed_rect")?;
        let moved=desk::damage::Rect::checked(211,119,16,16)
            .map_err(|_|"window_new_rect")?;
        let mut scene=Scene::new(old,fixed).map_err(|_|"window_scene")?;
        // Two independent window surfaces, no full resource transfer.
        paint_partial_damage(fb,vas,scene.first().rect,true)?;
        paint_partial_damage(fb,vas,scene.second().rect,true)?;
        next=submit_two_dirty_regions(vas,frames,notify_port,selected,next,
            old,fixed,0x574f_444d_4700_5000)?;
        await_host_capture("windows",b'W')?;
        captures+=1;

        // Transactional movement: repaint old background and the new
        // foreground position, while the fixed window remains byte-identical.
        let plan=scene.begin_move(FIRST_ID,moved).map_err(|_|"window_begin")?;
        paint_partial_damage(fb,vas,plan.old,false)?;
        paint_partial_damage(fb,vas,plan.new,true)?;
        next=submit_two_dirty_regions(vas,frames,notify_port,selected,next,
            plan.old,plan.new,0x574f_444d_4700_6000)?;
        await_host_capture("window_moved",b'V')?;
        captures+=1;
        scene.confirm_move(plan).map_err(|_|"window_confirm")?;
        if scene.first().rect!=moved||scene.second().rect!=fixed||
           scene.pending().is_some(){return Err("window_scene_commit");}

        // Revert both windows by sending only their own old drawn pixels;
        // the host must independently attest the entire 1024x768 screen.
        paint_partial_damage(fb,vas,scene.first().rect,false)?;
        paint_partial_damage(fb,vas,scene.second().rect,false)?;
        next=submit_two_dirty_regions(vas,frames,notify_port,selected,next,
            moved,fixed,0x574f_444d_4700_7000)?;
        await_host_capture("windows_restored",b'J')?;
        captures+=1;
        if page_digest(vas,desk::HEIGHT)!=desktop_digest{
            return Err("window_restore_digest");
        }
        serial::write_line(
            "WOLFOS_VIRTIO_GPU_WINDOW_MOVE_OK first=11,19,16,16 moved=211,119,16,16 fixed=811,401,32,16 visible_pixels=768 transfer_acks=6 flush_acks=6 capture_acks=3 host_pixel_authority=required no_union_transfer=1"
        );
    }
    #[cfg(feature="qemu-virtio-gpu-opaque-occlusion-smoke")]
    {
        use desk::opaque_scene::OpaqueScene;
        use desk::window_scene::{FIRST_ID,SECOND_ID};
        let old=desk::damage::Rect::checked(11,19,16,16)
            .map_err(|_|"opaque_old_rect")?;
        let second=desk::damage::Rect::checked(811,401,32,16)
            .map_err(|_|"opaque_fixed_rect")?;
        let over=desk::damage::Rect::checked(819,401,16,16)
            .map_err(|_|"opaque_over_rect")?;
        let mut scene=OpaqueScene::new(old,second).map_err(|_|"opaque_scene")?;
        // Red first window, blue second window: different RGB channel masks.
        // This makes clipping and z-order measurable, not just geometry.
        paint_opaque_region(fb,vas,scene.first().rect,0x00ff_0000)?;
        paint_opaque_region(fb,vas,scene.second().rect,0x0000_00ff)?;
        next=submit_two_dirty_regions(vas,frames,notify_port,selected,next,
            old,second,0x574f_4f43_4300_1000)?;
        await_host_capture("opaque_initial",b'B')?;
        captures+=1;

        // Red moves *inside* blue. The old red pixels are restored; in the
        // overlap, red wins because first is top-most. Only old/new dirty.
        let tx=scene.begin_move(FIRST_ID,over).map_err(|_|"opaque_move")?;
        paint_opaque_region(fb,vas,old,0)?;
        paint_opaque_region(fb,vas,over,0x00ff_0000)?;
        next=submit_two_dirty_regions(vas,frames,notify_port,selected,next,
            old,over,0x574f_4f43_4300_2000)?;
        await_host_capture("opaque_overlap",b'C')?;
        captures+=1;
        scene.confirm(tx).map_err(|_|"opaque_move_confirm")?;
        if scene.visible_owner(820,402)!=Some(FIRST_ID) {
            return Err("opaque_first_not_front");
        }

        // Raise the blue window. Its whole 32x16 rectangle is the only
        // damaged resource area, including the now-occluded red window.
        let lower=scene.begin_raise(SECOND_ID).map_err(|_|"opaque_lower")?;
        paint_opaque_region(fb,vas,second,0x0000_00ff)?;
        next=submit_opaque_dirty(vas,frames,notify_port,selected,next,
            second,0x574f_4f43_4300_3000)?;
        await_host_capture("opaque_blue_front",b'D')?;
        captures+=1;
        scene.confirm(lower).map_err(|_|"opaque_blue_confirm")?;
        if scene.visible_owner(820,402)!=Some(SECOND_ID) {
            return Err("opaque_blue_not_front");
        }

        // Raise red again, repainting only the formerly hidden 16x16 patch.
        let raise=scene.begin_raise(FIRST_ID).map_err(|_|"opaque_raise")?;
        paint_opaque_region(fb,vas,over,0x00ff_0000)?;
        next=submit_opaque_dirty(vas,frames,notify_port,selected,next,
            over,0x574f_4f43_4300_4000)?;
        await_host_capture("opaque_red_front",b'F')?;
        captures+=1;
        scene.confirm(raise).map_err(|_|"opaque_red_confirm")?;
        if scene.visible_owner(820,402)!=Some(FIRST_ID) {
            return Err("opaque_red_not_front");
        }

        // Blue's full region covers the overlaid red. One bounded transfer
        // erases both without an intermediate full framebuffer upload.
        paint_opaque_region(fb,vas,second,0)?;
        next=submit_opaque_dirty(vas,frames,notify_port,selected,next,
            second,0x574f_4f43_4300_5000)?;
        await_host_capture("opaque_restored",b'K')?;
        captures+=1;
        if page_digest(vas,desk::HEIGHT)!=desktop_digest {
            return Err("opaque_restore_digest");
        }
        serial::write_line(
            "WOLFOS_VIRTIO_GPU_OPAQUE_OK front=red_then_blue_then_red overlap=16x16 changed=768 outside=785664 transfer_acks=7 flush_acks=7 capture_acks=5 host_pixel_authority=required no_full_frame=1"
        );
    }
    // 2. Second real geometry: the same resource presented as 1024x384. Only
    //    the rows it owns are repainted and re-uploaded, so the desktop frame
    //    below row 384 stays byte-identical in device memory.
    let reduced_digest=stage_image(fb,vas,Image::Reduced)?;
    next=upload_bands(vas,frames,notify_port,selected,next,
        desk::ALT_BANDS,Image::Reduced,TX_FENCE_BASE)?;
    let alt_set=desk::alt_set_scanout(TX_SET_FENCE).map_err(|_|"scanout_set_wire")?;
    send_resource_command(vas,frames,notify_port,selected,next,
        &alt_set,TX_SET_FENCE)?;
    next+=1;
    let alt_flush=desk::alt_flush(TX_FLUSH_FENCE).map_err(|_|"scanout_flush_wire")?;
    send_resource_command(vas,frames,notify_port,selected,next,
        &alt_flush,TX_FLUSH_FENCE)?;
    next+=1;
    let reduced=await_host_attestation(
        b'S',REDUCED_STAGE_NONCE,desk::ALT_WIDTH,desk::ALT_HEIGHT,reduced_digest
    )?;
    captures+=1;
    if reduced.width()!=desk::ALT_WIDTH||reduced.height()!=desk::ALT_HEIGHT||
        reduced.nonce()!=REDUCED_STAGE_NONCE||reduced.digest()!=reduced_digest{
        return Err("attestation_binding");
    }
    // 3. The catalog only ever contains what the host proved. The device's own
    //    GET_DISPLAY_INFO geometry and the EDID refresh stay refused.
    let selection=wolfos_model::display_mode_catalog::prove_desktop_selection(
        DESKTOP_GENERATION,0,desktop,Some(reduced),
        Some((facts.device_width,facts.device_height)),
        facts.edid_refresh_millihz,
    )?;
    // 4. One real transaction: the device currently shows 1024x384 and the
    //    user asks for the attested desktop mode back.
    let mut modes=ModeCatalog::new(DESKTOP_GENERATION).map_err(|_|"catalog_generation")?;
    modes.record(desktop.entry(0)).map_err(|_|"catalog_record_desktop")?;
    modes.record(reduced.entry(0)).map_err(|_|"catalog_record_reduced")?;
    let current=modes.choose(DESKTOP_GENERATION,UserChoice{
        resolution:ResolutionChoice::Exact{width:desk::ALT_WIDTH,height:desk::ALT_HEIGHT},
        refresh:RefreshChoice::Automatic,
    }).map_err(|_|"catalog_current_mode")?;
    let mut tx=ModeChangeTransaction::begin(
        &modes,DESKTOP_GENERATION,current,
        UserChoice{
            resolution:ResolutionChoice::Exact{
                width:desk::WIDTH,height:desk::HEIGHT,
            },
            refresh:RefreshChoice::Automatic,
        },
        TX_TOKEN,0,
    ).map_err(|_|"mode_tx_plan")?.ok_or("mode_tx_noop")?;
    if tx.previous()!=current||tx.requested()!=desktop.entry(0){
        return Err("mode_tx_endpoints");
    }
    // 5. Apply for real: repaint the desktop rows and re-upload exactly the
    //    bands the reduced mode overwrote, then present the desktop rect.
    let restored_digest=stage_image(fb,vas,Image::Desktop)?;
    if restored_digest!=desktop_digest{return Err("desktop_restore_not_identical");}
    next=upload_bands(vas,frames,notify_port,selected,next,
        desk::ALT_BANDS,Image::Desktop,TX_FENCE_BASE+0x40)?;
    let set=desk::set_scanout(TX_SET_FENCE+1).map_err(|_|"scanout_set_wire")?;
    send_resource_command(vas,frames,notify_port,selected,next,
        &set,TX_SET_FENCE+1)?;
    next+=1;
    let flush=desk::flush(TX_FLUSH_FENCE+1).map_err(|_|"scanout_flush_wire")?;
    send_resource_command(vas,frames,notify_port,selected,next,
        &flush,TX_FLUSH_FENCE+1)?;
    next+=1;
    // 6. The device must really report the requested rectangle now.
    let readback=query_display_now(vas,frames,notify_port,selected,next)?;
    next+=1;
    // The device's own statement, printed before it is graded so a mismatch is
    // visible instead of implied.
    serial::write_fmt(format_args!(
        "WOLFOS_VIRTIO_GPU_DISPLAY_READBACK index={} enabled={} x={} y={} width={} height={} flags={}\n",
        next-1,readback.enabled,readback.x,readback.y,readback.width,
        readback.height,readback.flags
    ));
    // This device answers GET_DISPLAY_INFO with its *console* geometry (the
    // boot-time VGA mode) instead of the scanout rectangle the driver set, so
    // the readback is graded for exactly what it can prove:
    //  * our rectangle          -> the device really switched (strong),
    //  * the stable console one -> scanout attached and enabled (weak, named),
    //  * anything else          -> contradiction, never confirmed.
    if (readback.width,readback.height)==(facts.device_width,facts.device_height){
        if let Err(e)=tx.observe_scanout_enabled(readback.enabled==1){
            serial::write_fmt(format_args!(
                "WOLFOS_VIRTIO_GPU_MODE_TX_FAIL stage={} state={} enabled={}\n",
                e.label(),tx.state().label(),readback.enabled
            ));
            return Err("mode_tx_readback_enabled");
        }
    }else{
        let observed=ModeEntry::device_reported(0,readback.width,readback.height,
            RefreshEvidence::Unavailable);
        if let Err(e)=tx.observe_applied(observed){
            serial::write_fmt(format_args!(
                "WOLFOS_VIRTIO_GPU_MODE_TX_FAIL stage={} state={} readback={}x{}\n",
                e.label(),tx.state().label(),readback.width,readback.height
            ));
            return Err("mode_tx_readback_geometry");
        }
    }
    // 7. The user's verdict, measured by the host and graded by the state
    //    machine: an early or late claim is refused, not obeyed.
    let verdict=await_stage_verdict(
        b'T',APPLIED_STAGE_NONCE,desk::WIDTH,desk::HEIGHT,desktop_digest
    )?;
    captures+=1;
    let mut elapsed_ms=0u64;
    let mut verdict_source="host";
    let mut restore="unused";
    match verdict{
        StageVerdict::InsideWindow(attestation)=>{
            if attestation.width()!=desk::WIDTH||
                attestation.height()!=desk::HEIGHT||
                attestation.nonce()!=APPLIED_STAGE_NONCE||
                attestation.digest()!=desktop_digest{
                return Err("attestation_binding");
            }
            // Elapsed 0 is the host's own inside-window verdict: the attestation
            // arrived before the window closed.
            if let Err(e)=tx.confirm(
                TX_TOKEN,DESKTOP_GENERATION,attestation.entry(0),0
            ){
                serial::write_fmt(format_args!(
                    "WOLFOS_VIRTIO_GPU_MODE_TX_FAIL stage={} state={}\n",
                    e.label(),tx.state().label()
                ));
                return Err("mode_tx_confirm");
            }
        }
        StageVerdict::Expired{elapsed_ms:measured,by}=>{
            elapsed_ms=measured;
            verdict_source=by.label();
            if let Err(e)=tx.expire(measured){
                serial::write_fmt(format_args!(
                    "WOLFOS_VIRTIO_GPU_MODE_TX_FAIL stage={} state={} elapsed_ms={}\n",
                    e.label(),tx.state().label(),measured
                ));
                return Err("mode_tx_expiry");
            }
            // Roll back for real, then require host pixels again.
            let rollback_digest=stage_image(fb,vas,Image::Reduced)?;
            if rollback_digest!=reduced_digest{return Err("rollback_restore_not_identical");}
            next=upload_bands(vas,frames,notify_port,selected,next,
                desk::ALT_BANDS,Image::Reduced,TX_FENCE_BASE+0x80)?;
            let set=desk::alt_set_scanout(TX_SET_FENCE+2).map_err(|_|"scanout_set_wire")?;
            send_resource_command(vas,frames,notify_port,selected,next,
                &set,TX_SET_FENCE+2)?;
            next+=1;
            let flush=desk::alt_flush(TX_FLUSH_FENCE+2).map_err(|_|"scanout_flush_wire")?;
            send_resource_command(vas,frames,notify_port,selected,next,
                &flush,TX_FLUSH_FENCE+2)?;
            next+=1;
            let restored=await_host_attestation(
                b'R',ROLLBACK_STAGE_NONCE,desk::ALT_WIDTH,desk::ALT_HEIGHT,reduced_digest
            )?;
            captures+=1;
            tx.complete_rollback(restored.entry(0)).map_err(|_|"mode_tx_rollback")?;
            restore="verified";
        }
    }
    if !tx.resources_may_be_released(){
        return Err("mode_tx_open_transaction");
    }
    if tx.settled_mode()!=Some(tx.previous())&&
        tx.settled_mode()!=Some(tx.requested()){
        return Err("mode_tx_settled_mode");
    }
    let outcome=tx.outcome();
    let state=tx.state().label();
    // Bounded teardown of exactly this resource. The caller still resets the
    // device before any pinned frame may be freed.
    let clear=scanout::disable(true,CLEAR_FENCE).map_err(|_|"scanout_disable_wire")?;
    send_resource_command(vas,frames,notify_port,selected,next,&clear.bytes,CLEAR_FENCE)?;
    next+=1;
    let detach=desk::detach(DETACH_FENCE).map_err(|_|"detach_wire")?;
    send_resource_command(vas,frames,notify_port,selected,next,&detach,DETACH_FENCE)?;
    next+=1;
    let unref=desk::unref(UNREF_FENCE).map_err(|_|"unref_wire")?;
    send_resource_command(vas,frames,notify_port,selected,next,&unref,UNREF_FENCE)?;
    next+=1;
    Ok(DesktopEvidence{
        entries:selection.entries,
        selectable:selection.selectable,
        device_reported:selection.device_reported,
        device_claim:selection.device_claim,
        device_width:facts.device_width,
        device_height:facts.device_height,
        edid_millihz:facts.edid_refresh_millihz,
        automatic_width:selection.automatic_width,
        automatic_height:selection.automatic_height,
        second_width:selection.second_width,
        second_height:selection.second_height,
        refresh:selection.refresh.label(),
        captures,
        backing_entries:plan.entries,
        used_idx:next-1,
        tx_state:state,
        tx_outcome:outcome,
        tx_from_width:tx.previous().width,
        tx_from_height:tx.previous().height,
        tx_to_width:tx.requested().width,
        tx_to_height:tx.requested().height,
        tx_deadline_ms:tx.deadline_ms(),
        tx_elapsed_ms:elapsed_ms,
        tx_verdict_source:verdict_source,
        tx_readback:tx.applied_label(),
        tx_restore:restore,
    })
}

#[cfg(feature="qemu-virtio-gpu-native-rollback-smoke")]
fn verify_mode_catalog(
    vas:&[u64;FRAMES],facts:CatalogFacts,
    attestations:&[Option<wolfos_model::display_mode_catalog::Attestation>;3],
)->Result<(),&'static str>{
    use wolfos_model::display_mode_catalog::{
        CatalogError,ModeCatalog,ModeEntry,RefreshEvidence,
    };
    const GENERATION:u64=1;
    const TOKEN:u64=0x574f_4c46_4d4f_4445;
    // Any GPU command would advance the device's used index. Catalog work is
    // pure policy: it must consume no completion and touch no register.
    let read_used=||{
        fence(Ordering::SeqCst);
        u16::from_le(unsafe{((vas[2]+2)as *const u16).read_volatile()})
    };
    let before=read_used();
    let mut modes=ModeCatalog::new(GENERATION).map_err(|_|"catalog_generation")?;
    // Only geometry the host really attested with a nonce-bound pixel digest.
    // The driver cannot assert HostVerifiedApplied on its own any more.
    let mut attested=0usize;
    for attestation in attestations.iter().copied(){
        let Some(attestation)=attestation else{continue;};
        modes.record(attestation.entry(0)).map_err(|_|"catalog_record_attested")?;
        attested+=1;
    }
    let unattested=attestations.len()-attested;
    // Fail closed: with no genuine host attestation nothing may be selectable.
    if attested==0{
        if modes.choose(GENERATION,mode_policy::UserChoice::AUTOMATIC)
            !=Err(CatalogError::NoSelectableMode){
            return Err("catalog_selectable_without_attestation");
        }
    }
    // A subset must not inherit an unattested geometry: drop the 64x64 active
    // attestation and the automatic choice must fall back to 32x32, proving
    // the selection really depends on host evidence rather than a constant.
    if let Some(reduced)=attestations[1]{
        let mut reduced_only=ModeCatalog::new(GENERATION).map_err(|_|"catalog_generation")?;
        reduced_only.record(reduced.entry(0))
            .map_err(|_|"catalog_record_subset")?;
        let subset=reduced_only.choose(GENERATION,mode_policy::UserChoice::AUTOMATIC)
            .map_err(|_|"catalog_subset_automatic")?;
        if subset.width!=32||subset.height!=32{
            return Err("catalog_automatic_ignored_attestation_subset");
        }
    }
    // GET_DISPLAY_INFO's own claim is recorded but stays non-selectable.
    modes.record(ModeEntry::device_reported(0,facts.device_width,
        facts.device_height,RefreshEvidence::Unavailable))
        .map_err(|_|"catalog_record_device")?;
    let automatic=modes.choose(GENERATION,mode_policy::UserChoice::AUTOMATIC)
        .map_err(|_|"catalog_automatic")?;
    if automatic.width!=64||automatic.height!=64{
        return Err("catalog_automatic_unproven_geometry");
    }
    if automatic.refresh!=RefreshEvidence::Unavailable{
        return Err("catalog_automatic_invented_refresh");
    }
    let manual=modes.choose(GENERATION,mode_policy::UserChoice{
        resolution:mode_policy::ResolutionChoice::Exact{width:32,height:32},
        refresh:mode_policy::RefreshChoice::Automatic,
    }).map_err(|_|"catalog_manual_32x32")?;
    if manual.width!=32||manual.height!=32{return Err("catalog_manual_geometry");}
    if manual.refresh!=RefreshEvidence::Unavailable{
        return Err("catalog_manual_invented_refresh");
    }
    // The device's own reported scanout must never authorize a switch.
    if modes.choose(GENERATION,mode_policy::UserChoice{
        resolution:mode_policy::ResolutionChoice::Exact{
            width:facts.device_width,height:facts.device_height,
        },
        refresh:mode_policy::RefreshChoice::Automatic,
    })!=Err(CatalogError::UnprovenGpuTiming){
        return Err("catalog_device_reported_accepted");
    }
    // Every advertised EDID geometry must be refused as unproven.
    let mut edid_refused=0usize;
    for (width,height) in facts.edid_geometries[..facts.edid_geometry_len].iter().copied(){
        match modes.choose(GENERATION,mode_policy::UserChoice{
            resolution:mode_policy::ResolutionChoice::Exact{width,height},
            refresh:mode_policy::RefreshChoice::Automatic,
        }){
            Err(CatalogError::UnprovenGpuTiming)=>edid_refused+=1,
            _=>return Err("catalog_edid_only_mode_accepted"),
        }
    }
    // An EDID hertz value is monitor data, not a programmable GPU rate.
    if modes.choose(GENERATION,mode_policy::UserChoice{
        resolution:mode_policy::ResolutionChoice::Automatic,
        refresh:mode_policy::RefreshChoice::ExactMilliHz(facts.edid_refresh_millihz),
    })!=Err(CatalogError::RefreshNotProgrammable){
        return Err("catalog_edid_refresh_accepted");
    }
    let plan=modes.plan_change(GENERATION,automatic,mode_policy::UserChoice{
        resolution:mode_policy::ResolutionChoice::Exact{width:32,height:32},
        refresh:mode_policy::RefreshChoice::Automatic,
    },TOKEN,1_000).map_err(|_|"catalog_plan")?.ok_or("catalog_plan_missing")?;
    if plan.rollback_target()!=automatic{return Err("catalog_plan_rollback_target");}
    if plan.confirm(TOKEN,GENERATION,manual,2_000)!=Ok(manual){
        return Err("catalog_confirm_readback");
    }
    if plan.confirm(TOKEN,GENERATION,automatic,2_000)!=Err(CatalogError::DeviceDidNotApply){
        return Err("catalog_confirm_unapplied_mode");
    }
    if modes.plan_change(GENERATION,automatic,mode_policy::UserChoice::AUTOMATIC,
        TOKEN,1_000)!=Ok(None){
        return Err("catalog_automatic_change_not_noop");
    }
    let after=read_used();
    if after!=before{return Err("catalog_consumed_gpu_command");}
    serial::write_fmt(format_args!(
        "WOLFOS_DISPLAY_CATALOG_OK generation={} entries={} selectable={} attested={} unattested={} device_reported={} device_width={} device_height={} automatic_width={} automatic_height={} automatic_refresh={} automatic_change_required=0 manual_32x32=accepted manual_32x32_refresh={} device_reported_mode=rejected:{} edid_advertised={} edid_refused={} edid_hz_request=rejected:{} plan=some plan_confirm=accepted plan_wrong_readback=rejected:{} confirmation_window_ms={} gpu_commands_sent=0 used_idx_before={} used_idx_after={} refusal_capture_acks=1 host_pixels_verified_by_kernel=0\n",
        GENERATION,modes.entries().len(),modes.selectable_count(),attested,unattested,
        modes.device_reported_count(),facts.device_width,facts.device_height,
        automatic.width,automatic.height,automatic.refresh_label(),
        manual.refresh_label(),CatalogError::UnprovenGpuTiming.label(),
        facts.edid_mode_count,edid_refused,
        CatalogError::RefreshNotProgrammable.label(),
        CatalogError::DeviceDidNotApply.label(),
        wolfos_model::display_mode_catalog::CONFIRM_WINDOW_MS,before,after
    ));
    Ok(())
}

#[cfg(feature="qemu-virtio-gpu-resource2d-smoke")]
#[cfg(not(feature = "qemu-virtio-gpu-desktop-scanout-smoke"))]
#[cfg(any(
    test,
    all(
        feature = "qemu-virtio-gpu-display-info-smoke",
        not(feature = "qemu-virtio-gpu-desktop-scanout-smoke"),
    ),
))]
fn query_resource2d(
    vas:&[u64;FRAMES], frames:&[u64;FRAMES], notify_port:u64, selected:u16,
    #[cfg(feature="qemu-virtio-gpu-native-rollback-smoke")] facts:CatalogFacts,
) -> Result<(),&'static str> {
    const CREATE_FENCE:u64=0x574f_4c46_3244_4352;
    const UNREF_FENCE:u64=0x574f_4c46_3244_5552;
    #[cfg(feature="qemu-virtio-gpu-attach-backing-smoke")]
    const ATTACH_FENCE:u64=0x574f_4c46_3244_4154;
    #[cfg(feature="qemu-virtio-gpu-attach-backing-smoke")]
    const DETACH_FENCE:u64=0x574f_4c46_3244_4454;
    #[cfg(feature="qemu-virtio-gpu-transfer2d-smoke")]
    const TRANSFER_FENCE:u64=0x574f_4c46_3244_5452;
    #[cfg(feature="qemu-virtio-gpu-scanout-live-smoke")]
    const SET_FENCE:u64=0x574f_4c46_3244_5343;
    #[cfg(feature="qemu-virtio-gpu-scanout-live-smoke")]
    const FLUSH_FENCE:u64=0x574f_4c46_3244_464c;
    #[cfg(feature="qemu-virtio-gpu-scanout-live-smoke")]
    const CLEAR_FENCE:u64=0x574f_4c46_3244_434c;
    #[cfg(feature="qemu-virtio-gpu-native-rollback-smoke")]
    const SHRINK_SET_FENCE:u64=0x574f_4c46_4e53_5431;
    #[cfg(feature="qemu-virtio-gpu-native-rollback-smoke")]
    const SHRINK_FLUSH_FENCE:u64=0x574f_4c46_4e46_4c31;
    #[cfg(feature="qemu-virtio-gpu-native-rollback-smoke")]
    const EXPAND_SET_FENCE:u64=0x574f_4c46_4e53_5432;
    #[cfg(feature="qemu-virtio-gpu-native-rollback-smoke")]
    const EXPAND_FLUSH_FENCE:u64=0x574f_4c46_4e46_4c32;
    #[cfg(all(feature="qemu-virtio-gpu-scanout-live-smoke",
              not(feature="qemu-virtio-gpu-native-rollback-smoke")))]
    scanout::unique_fences([
        CREATE_FENCE,ATTACH_FENCE,TRANSFER_FENCE,SET_FENCE,FLUSH_FENCE,
        CLEAR_FENCE,DETACH_FENCE,UNREF_FENCE
    ]).map_err(|_|"scanout_fence_reused")?;
    #[cfg(feature="qemu-virtio-gpu-native-rollback-smoke")]
    scanout::unique_fences([
        CREATE_FENCE,ATTACH_FENCE,TRANSFER_FENCE,SET_FENCE,FLUSH_FENCE,
        SHRINK_SET_FENCE,SHRINK_FLUSH_FENCE,EXPAND_SET_FENCE,
        EXPAND_FLUSH_FENCE,CLEAR_FENCE,DETACH_FENCE,UNREF_FENCE
    ]).map_err(|_|"native_rollback_fence_reused")?;
    #[cfg(feature="qemu-virtio-gpu-transfer2d-smoke")]
    transfer::distinct_fences([
        CREATE_FENCE,ATTACH_FENCE,TRANSFER_FENCE,DETACH_FENCE,UNREF_FENCE
    ]).map_err(|_|"transfer_fence_reused")?;
    #[cfg(feature="qemu-virtio-gpu-attach-backing-smoke")]
    backing::distinct_fences([CREATE_FENCE,ATTACH_FENCE,DETACH_FENCE,UNREF_FENCE])
        .map_err(|_|"fence_reused")?;
    let create=resource::create(resource::RESOURCE_ID,64,64,CREATE_FENCE)
        .map_err(|_|"create_wire")?;
    send_resource_command(vas,frames,notify_port,selected,3,
        &create.bytes[..create.len],create.fence)?;
    #[cfg(feature="qemu-virtio-gpu-attach-backing-smoke")]
    {
        // Four zeroed, PMM-owned 4KiB pages are disjoint from controlq pages,
        // and remain pinned until detach acknowledgement AND device reset.
        let pages=[frames[5],frames[6],frames[7],frames[8]];
        #[cfg(feature="qemu-virtio-gpu-transfer2d-smoke")]
        paint_transfer_pattern(vas)?;
        let attach=backing::attach(resource::RESOURCE_ID,true,pages,ATTACH_FENCE)
            .map_err(|_|"attach_wire")?;
        send_resource_command(vas,frames,notify_port,selected,4,
            &attach.bytes[..attach.len],attach.fence)?;
        #[cfg(feature="qemu-virtio-gpu-transfer2d-smoke")]
        {
            // Genuine host-read transfer: 64x64x4 bytes, exact offset zero.
            // The device response proves acceptance, NOT host pixel readback.
            let command=transfer::encode(resource::RESOURCE_ID,true,64,64,0,TRANSFER_FENCE)
                .map_err(|_|"transfer_wire")?;
            fence(Ordering::SeqCst);
            send_resource_command(vas,frames,notify_port,selected,5,
                &command.bytes,command.fence)?;
            // The device must not modify our four guest-owned source pages.
            verify_transfer_pattern(vas)?;
        }
        #[cfg(feature="qemu-virtio-gpu-scanout-live-smoke")]
        {
            // First capture the QEMU display BEFORE this driver binds it.
            await_host_capture("baseline",b'B')?;
            let set=scanout::set(resource::RESOURCE_ID,true,0,0,64,64,SET_FENCE)
                .map_err(|_|"scanout_set_wire")?;
            send_resource_command(vas,frames,notify_port,selected,6,
                &set.bytes,set.fence)?;
            let flush=scanout::flush(resource::RESOURCE_ID,true,0,0,64,64,FLUSH_FENCE)
                .map_err(|_|"scanout_flush_wire")?;
            send_resource_command(vas,frames,notify_port,selected,7,
                &flush.bytes,flush.fence)?;
            // Host captures a QMP PPM and answers with a nonce-bound pixel
            // digest. Without that reply the catalog gets no evidence at all.
            #[cfg(feature="qemu-virtio-gpu-native-rollback-smoke")]
            let mut attestations=[None;3];
            #[cfg(feature="qemu-virtio-gpu-native-rollback-smoke")]
            {
                attestations[0]=Some(await_host_attestation(
                    b'A',ACTIVE_NONCE,64,64,source_digest(64,64)?
                )?);
            }
            #[cfg(not(feature="qemu-virtio-gpu-native-rollback-smoke"))]
            await_host_capture("active",b'A')?;
            #[cfg(feature="qemu-virtio-gpu-native-rollback-smoke")]
            {
                // Native VirtIO rectangle change: same pinned 64x64 resource,
                // no reset, DMA replacement, detach or extra PMM allocations.
                let shrink=scanout::set_32(
                    resource::RESOURCE_ID,true,SHRINK_SET_FENCE
                ).map_err(|_|"native_shrink_wire")?;
                send_resource_command(vas,frames,notify_port,selected,8,
                    &shrink.bytes,shrink.fence)?;
                let shrunk_flush=scanout::flush_32(
                    resource::RESOURCE_ID,true,SHRINK_FLUSH_FENCE
                ).map_err(|_|"native_shrink_flush_wire")?;
                send_resource_command(vas,frames,notify_port,selected,9,
                    &shrunk_flush.bytes,shrunk_flush.fence)?;
                attestations[1]=Some(await_host_attestation(
                    b'M',REDUCED_NONCE,32,32,source_digest(32,32)?
                )?);
                let expand=scanout::set(resource::RESOURCE_ID,true,
                    0,0,64,64,EXPAND_SET_FENCE
                ).map_err(|_|"native_expand_wire")?;
                send_resource_command(vas,frames,notify_port,selected,10,
                    &expand.bytes,expand.fence)?;
                let expanded_flush=scanout::flush(resource::RESOURCE_ID,true,
                    0,0,64,64,EXPAND_FLUSH_FENCE
                ).map_err(|_|"native_expand_flush_wire")?;
                send_resource_command(vas,frames,notify_port,selected,11,
                    &expanded_flush.bytes,expanded_flush.fence)?;
                attestations[2]=Some(await_host_attestation(
                    b'E',REEXPANDED_NONCE,64,64,source_digest(64,64)?
                )?);
                // Pure-policy catalog evidence: refuses every EDID-only and
                // device-reported geometry, and must not alter the display.
                verify_mode_catalog(vas,facts,&attestations)?;
                await_host_capture("refused",b'F')?;
            }
            let clear=scanout::disable(true,CLEAR_FENCE)
                .map_err(|_|"scanout_disable_wire")?;
            #[cfg(feature="qemu-virtio-gpu-native-rollback-smoke")]
            let clear_index=12;
            #[cfg(not(feature="qemu-virtio-gpu-native-rollback-smoke"))]
            let clear_index=8;
            send_resource_command(vas,frames,notify_port,selected,clear_index,
                &clear.bytes,clear.fence)?;
            // Host verifies the scanout pattern disappears. Original console
            // geometry is NOT restored by resource_id=0 in this QEMU model.
            await_host_capture("disabled",b'D')?;
        }
        let detach=backing::detach(resource::RESOURCE_ID,true,DETACH_FENCE)
            .map_err(|_|"detach_wire")?;
        #[cfg(feature="qemu-virtio-gpu-native-rollback-smoke")]
        let detach_index=13;
        #[cfg(all(feature="qemu-virtio-gpu-scanout-live-smoke",
                  not(feature="qemu-virtio-gpu-native-rollback-smoke")))]
        let detach_index=9;
        #[cfg(all(feature="qemu-virtio-gpu-transfer2d-smoke",
                  not(feature="qemu-virtio-gpu-scanout-live-smoke")))]
        let detach_index=6;
        #[cfg(not(feature="qemu-virtio-gpu-transfer2d-smoke"))]
        let detach_index=5;
        send_resource_command(vas,frames,notify_port,selected,detach_index,
            &detach.bytes[..detach.len],detach.fence)?;
    }
    // Acknowledged explicit host-resource destruction is mandatory.
    let unref=resource::unref(resource::RESOURCE_ID,true,UNREF_FENCE)
        .map_err(|_|"unref_wire")?;
    #[cfg(feature="qemu-virtio-gpu-native-rollback-smoke")]
    let unref_index=14;
    #[cfg(all(feature="qemu-virtio-gpu-scanout-live-smoke",
              not(feature="qemu-virtio-gpu-native-rollback-smoke")))]
    let unref_index=10;
    #[cfg(all(feature="qemu-virtio-gpu-transfer2d-smoke",
              not(feature="qemu-virtio-gpu-scanout-live-smoke")))]
    let unref_index=7;
    #[cfg(all(feature="qemu-virtio-gpu-attach-backing-smoke",
              not(feature="qemu-virtio-gpu-transfer2d-smoke")))]
    let unref_index=6;
    #[cfg(not(feature="qemu-virtio-gpu-attach-backing-smoke"))]
    let unref_index=4;
    send_resource_command(vas,frames,notify_port,selected,unref_index,
        &unref.bytes[..unref.len],unref.fence)?;
    Ok(())
}

const SLOT:u64=0x0000_4000_0000_b000;
// Desktop scanout pins a real 3 MiB resource: 5 controlq pages plus the 768
// backing pages that hold the framebuffer rows.
#[cfg(feature="qemu-virtio-gpu-desktop-scanout-smoke")]
const FRAMES:usize=5+wolfos_model::virtio_gpu_desktop_wire::PAGES;
#[cfg(all(feature="qemu-virtio-gpu-attach-backing-smoke",
          not(feature="qemu-virtio-gpu-desktop-scanout-smoke")))]
const FRAMES:usize=9;
// Two heads, each with its own 1024x768 resource (ADR-0391).
#[cfg(feature="qemu-virtio-gpu-dual-head-smoke")]
const FRAMES:usize=crate::wolfdisplay_heads::BACKING+crate::wolfdisplay_heads::PAGES;
#[cfg(all(not(feature="qemu-virtio-gpu-attach-backing-smoke"),
          not(feature="qemu-virtio-gpu-desktop-scanout-smoke"),
          not(feature="qemu-virtio-gpu-dual-head-smoke")))]
const FRAMES:usize=5;
#[repr(C)]
#[derive(Clone,Copy)]
struct Desc{addr:u64,len:u32,flags:u16,next:u16}
struct TableAllocator;
unsafe impl FrameAllocator<Size4KiB> for TableAllocator{
    fn allocate_frame(&mut self)->Option<PhysFrame>{
        Some(PhysFrame::containing_address(PhysAddr::new(pmm::allocate_frame()?)))
    }
}
fn outside_ram(base:u64,entries:&[&Entry])->bool{
    let Some(end)=base.checked_add(mmio::PAGE_BYTES)else{return false;};
    for e in entries.iter().copied(){
        if !matches!(e.type_,
            MEMMAP_USABLE|MEMMAP_BOOTLOADER_RECLAIMABLE|
            MEMMAP_EXECUTABLE_AND_MODULES|MEMMAP_ACPI_RECLAIMABLE|
            MEMMAP_ACPI_NVS|MEMMAP_FRAMEBUFFER
        ){continue;}
        let Some(stop)=e.base.checked_add(e.length)else{return false;};
        if base<stop&&e.base<end{return false;}
    }
    true
}
fn owned_frames_valid(l:queue::Layout,f:&[u64;FRAMES])->bool{
    if queue::validate_future_regions(l,f[0],f[1],f[2]).is_err(){
        return false;
    }
    for i in 0..FRAMES{
        if f[i]==0||f[i]%queue::PAGE_BYTES!=0||
            f[i].checked_add(queue::PAGE_BYTES).is_none(){
            return false;
        }
        for j in 0..i{
            if f[i]==f[j]{return false;}
        }
    }
    l.selected>=2&&l.selected.is_power_of_two()&&l.desc_pages==1&&
    l.avail_pages==1&&l.used_pages==1
}
pub fn verify(hhdm:u64,entries:&[&Entry],
    common:pci::QemuBarWindow,
    cap:pci::QemuNotifyWindow, layout:queue::Layout,
    fb:&wolfos_model::virtio_gpu_desktop_wire::Framebuffer)->bool{
    #[cfg(not(feature="qemu-virtio-gpu-desktop-scanout-smoke"))]
    let _=fb;
    let mut witness=[0u64;FRAMES];
    for (i,f) in witness.iter_mut().enumerate(){*f=(i as u64+1)*4096;}
    if x86_64::instructions::interrupts::are_enabled()||
       !owned_frames_valid(layout,&witness) {
        serial::write_line("WOLFOS_VIRTIO_GPU_DISPLAY_INFO_FAIL layout_or_irq");
        return false;
    }
    let span=match mmio::check(mmio::Window{
        bar_base:common.physical_base,bar_bytes:common.aperture_bytes,
        offset:common.common_offset,length:common.common_length,
        is_memory:common.is_memory,
    }){
        Ok(s)=>s,Err(e)=>{
            serial::write_fmt(format_args!("WOLFOS_VIRTIO_GPU_DISPLAY_INFO_FAIL common={e:?}\n"));
            return false;
        }
    };
    if !outside_ram(span.physical_page,entries)||
       cap.physical_base!=common.physical_base||
       cap.aperture_bytes!=common.aperture_bytes{
        serial::write_line("WOLFOS_VIRTIO_GPU_DISPLAY_INFO_FAIL mmio_aperture");
        return false;
    }
    let (cr3_frame,_)=Cr3::read();
    let Some(pml4_va)=hhdm.checked_add(cr3_frame.start_address().as_u64())
        .and_then(|a|VirtAddr::try_new(a).ok())else{
        serial::write_line("WOLFOS_VIRTIO_GPU_DISPLAY_INFO_FAIL cr3");
        return false;
    };
    let Some(hhdm_va)=VirtAddr::try_new(hhdm).ok()else{
        serial::write_line("WOLFOS_VIRTIO_GPU_DISPLAY_INFO_FAIL hhdm");
        return false;
    };
    // SAFETY: only BSP, no AP and interrupts disabled; PML4 in RAM HHDM.
    let pml4=unsafe{&mut *pml4_va.as_mut_ptr::<PageTable>()};
    let mut mapper=unsafe{OffsetPageTable::new(pml4,hhdm_va)};
    let target=VirtAddr::new(SLOT);
    if mapper.translate_addr(target).is_some(){
        serial::write_line("WOLFOS_VIRTIO_GPU_DISPLAY_INFO_FAIL slot_occupied");
        return false;
    }
    let page=Page::<Size4KiB>::containing_address(target);
    let frame=PhysFrame::<Size4KiB>::containing_address(
        PhysAddr::new(span.physical_page));
    let flags=PageTableFlags::PRESENT|PageTableFlags::WRITABLE|
        PageTableFlags::NO_CACHE|PageTableFlags::WRITE_THROUGH;
    let Ok(flush)=(unsafe{mapper.map_to(page,frame,flags,&mut TableAllocator)})else{
        serial::write_line("WOLFOS_VIRTIO_GPU_DISPLAY_INFO_FAIL map");
        return false;
    };
    flush.flush();
    let mapped=mapper.translate_addr(target).map(|p|p.as_u64())==
        Some(span.physical_page);
    let start=SLOT+span.page_offset;
    let rd16=|a:u64|->u16{
        u16::from_le(unsafe{((start+a)as *const u16).read_volatile()})
    };
    let rd32=|a:u64|->u32{
        u32::from_le(unsafe{((start+a)as *const u32).read_volatile()})
    };
    let rd64=|a:u64|->u64{
        u64::from(rd32(a))|(u64::from(rd32(a+4))<<32)
    };
    let wr16=|a:u64,v:u16|{
        unsafe{((start+a)as *mut u16).write_volatile(v.to_le());}
    };
    let wr32=|a:u64,v:u32|{
        unsafe{((start+a)as *mut u32).write_volatile(v.to_le());}
    };
    let wr64=|a:u64,v:u64|{
        wr32(a,v as u32);wr32(a+4,(v>>32)as u32);
    };
    let st=(start+off::DEVICE_STATUS_OFFSET)as *mut u8;
    // Common and notify capabilities may reside on distinct pages of
    // the same measured BAR (QEMU: 0x1000 and 0x3000). Own both PTEs.
    let mut notify_register:Option<u64>=None;
    let mut notify_mapping:Option<(Page<Size4KiB>,u64)>=None;
    let preflight=if mapped{
        let selected=rd16(off::QUEUE_SELECTOR_OFFSET);
        let enable=rd16(off::QUEUE_ENABLE_OFFSET);
        let size=rd16(off::QUEUE_SIZE_OFFSET);
        let queue_off=rd16(queue::QUEUE_NOTIFY_OFF);
        let valid=unsafe{st.read_volatile()}==0&&selected==0&&enable==0&&
            rd32(off::FEATURE_SELECTOR_OFFSET)==0&&rd32(8)==0&&
            size>=layout.selected&&rd16(queue::NUM_QUEUES)>=2&&
            rd64(queue::QUEUE_DESC)==0&&rd64(queue::QUEUE_DRIVER)==0&&
            rd64(queue::QUEUE_DEVICE)==0;
        if valid{
            let c=notify::Capability{
                bar_base:cap.physical_base,bar_bytes:cap.aperture_bytes,
                cap_offset:cap.notify_offset,cap_length:cap.notify_length,
                multiplier:cap.notify_multiplier,
                same_measured_bar:cap.same_measured_bar,
            };
            if let Ok(reg)=notify::resolve(c,queue_off){
                if outside_ram(reg.physical_page,entries){
                    if reg.physical_page==span.physical_page{
                        notify_register=Some(SLOT+reg.page_offset);
                    }else{
                        // Independently map exactly one further validated
                        // MMIO page; never alias common_cfg's virtual slot.
                        let notify_va=VirtAddr::new(SLOT+mmio::PAGE_BYTES);
                        if mapper.translate_addr(notify_va).is_none(){
                            let notify_page=Page::<Size4KiB>::containing_address(notify_va);
                            let notify_frame=PhysFrame::<Size4KiB>::containing_address(
                                PhysAddr::new(reg.physical_page));
                            if let Ok(flush)=unsafe{
                                mapper.map_to(notify_page,notify_frame,flags,&mut TableAllocator)
                            }{
                                flush.flush();
                                // Keep the mapping for unconditional cleanup
                                // even if the translation verification fails.
                                notify_mapping=Some((notify_page,reg.physical_page));
                                if mapper.translate_addr(notify_va).map(|p|p.as_u64())==
                                    Some(reg.physical_page){
                                    notify_register=Some(
                                        SLOT+mmio::PAGE_BYTES+reg.page_offset);
                                }
                            }
                        }
                    }
                }
            }
        }
        valid&&notify_register.is_some()
    }else{false};

    // Baseline after persistent paging table allocations.
    let baseline=pmm::statistics().allocated_frames;
    let mut frames=[0u64;FRAMES];
    let mut acquired=0usize;
    if preflight{
        for f in &mut frames{
            match pmm::allocate_frame(){
                Some(a)=>{*f=a;acquired+=1;}
                None=>break,
            }
        }
    }
    let addresses_ok=acquired==FRAMES&&owned_frames_valid(layout,&frames);
    let mut zeroed=addresses_ok;
    let mut vas=[0u64;FRAMES];
    if addresses_ok{
        for (i,p)in frames.iter().copied().enumerate(){
            let Some(va)=hhdm.checked_add(p).and_then(|a|VirtAddr::try_new(a).ok())else{
                zeroed=false;break;
            };
            vas[i]=va.as_u64();
            // SAFETY: these are FRAMES exclusively PMM-owned, 4KiB
            // HHDM-mapped usable-RAM frames in a single-vCPU QEMU guest.
            let ptr=va.as_mut_ptr::<u8>();
            unsafe{core::ptr::write_bytes(ptr,0,queue::PAGE_BYTES as usize);}
            for n in 0..queue::PAGE_BYTES as usize{
                if unsafe{ptr.add(n).read_volatile()}!=0{
                    zeroed=false;break;
                }
            }
            if !zeroed{break;}
        }
    }
    let mut exposed=false;
    let mut reset_confirmed=false;
    #[cfg(feature="qemu-virtio-gpu-scanout-reset-smoke")]
    let mut reset_capture_ok=false;
    let mut completed=false;
    let mut did_notify=false;
    let mut display_info:Option<display::DisplayOne>=None;
    #[cfg(feature="qemu-virtio-gpu-edid-live-smoke")]
    let mut edid_info:Option<EdidProof>=None;
    #[cfg(feature="qemu-virtio-gpu-dual-head-smoke")]
    let mut scanouts_all:Option<display::DisplayInfoAll>=None;
    #[cfg(feature="qemu-virtio-gpu-dual-head-smoke")]
    let mut dual:Option<DualHeads>=None;
    #[cfg(feature="qemu-virtio-gpu-dual-head-smoke")]
    let mut drawn:Option<crate::wolfdisplay_heads::Drawn>=None;
    // SAFETY: this isolated proof is on the BSP with interrupts disabled
    // and no AP or second invocation. The static address ledger is kept
    // until reset, even if a large scanout command fails.
    #[cfg(feature="qemu-virtio-gpu-dual-head-smoke")]
    let large_backing=unsafe{&mut *(&raw mut crate::wolfdisplay_heads::LARGE_BACKING)};
    #[cfg(feature="qemu-virtio-gpu-resource2d-smoke")]
    let mut resource_done=false;
    #[cfg(feature="qemu-virtio-gpu-desktop-scanout-smoke")]
    let mut desktop_entries=0usize;
    #[cfg(feature="qemu-virtio-gpu-desktop-scanout-smoke")]
    let mut desktop_used_idx=0u16;
    #[cfg(feature="qemu-virtio-gpu-desktop-scanout-smoke")]
    let mut desktop_captures=0u32;
    #[cfg(feature="qemu-virtio-gpu-desktop-scanout-smoke")]
    let mut desktop_catalog=false;
    if zeroed{
        // Wire layout is 16-byte LE descriptors and a bare 24-byte GPU
        // header; available ring flags=0, head[0]=0, then idx=1.
        // Device may write ONLY into the separate 408-byte response page.
        let descriptors=vas[0] as *mut Desc;
        let first=Desc{
            addr:frames[3].to_le(),len:(display::REQUEST_BYTES as u32).to_le(),
            flags:1u16.to_le(),next:1u16.to_le(),
        };
        let second=Desc{
            addr:frames[4].to_le(),len:(display::RESPONSE_BYTES as u32).to_le(),
            flags:2u16.to_le(),next:0,
        };
        unsafe{
            descriptors.write_volatile(first);
            descriptors.add(1).write_volatile(second);
            (vas[3] as *mut u32).write_volatile(display::CMD_GET_DISPLAY_INFO.to_le());
        }
        fence(Ordering::SeqCst);
        // Modern VirtIO VERSION_1 handshake, ACK→DRIVER→FEATURES_OK.
        unsafe{st.write_volatile(0);}
        let initial_reset=unsafe{st.read_volatile()};
        unsafe{st.write_volatile(1);}
        let ack=unsafe{st.read_volatile()};
        unsafe{st.write_volatile(3);}
        let driver=unsafe{st.read_volatile()};
        #[cfg(feature="qemu-virtio-gpu-edid-live-smoke")]
        let edid_advertised=rd32(off::DEVICE_FEATURE_OFFSET)&off::GPU_FEATURE_EDID!=0;
        #[cfg(feature="qemu-virtio-gpu-edid-live-smoke")]
        if edid_advertised {
            wr32(8,0);
            wr32(12,off::GPU_FEATURE_EDID);
        }
        wr32(8,1);let selector_one=rd32(8);
        wr32(12,1);let negotiated=rd32(12);
        wr32(8,0);let selector_zero=rd32(8);
        #[cfg(feature="qemu-virtio-gpu-edid-live-smoke")]
        let edid_accepted=rd32(12)==off::GPU_FEATURE_EDID;
        unsafe{st.write_volatile(11);}
        let features=unsafe{st.read_volatile()};
        let handshake=initial_reset==0&&ack==1&&driver==3&&
            selector_one==1&&negotiated==1&&selector_zero==0&&
            features==11;
        #[cfg(feature="qemu-virtio-gpu-edid-live-smoke")]
        let handshake=handshake&&edid_advertised&&edid_accepted;
        if handshake{
            wr16(off::QUEUE_SELECTOR_OFFSET,0);
            wr16(off::QUEUE_SIZE_OFFSET,layout.selected);
            exposed=true;
            wr64(queue::QUEUE_DESC,frames[0]);
            wr64(queue::QUEUE_DRIVER,frames[1]);
            wr64(queue::QUEUE_DEVICE,frames[2]);
            wr16(off::QUEUE_ENABLE_OFFSET,1);
            let ring_ok=rd16(off::QUEUE_SIZE_OFFSET)==layout.selected&&
                rd64(queue::QUEUE_DESC)==frames[0]&&
                rd64(queue::QUEUE_DRIVER)==frames[1]&&
                rd64(queue::QUEUE_DEVICE)==frames[2]&&
                rd16(off::QUEUE_ENABLE_OFFSET)==1;
            if ring_ok{
                unsafe{st.write_volatile(15);}
                if unsafe{st.read_volatile()}==15{
                    // With driver ready, publish exactly one available head.
                    unsafe{
                        ((vas[1]+4)as *mut u16).write_volatile(0u16.to_le());
                    }
                    fence(Ordering::SeqCst);
                    unsafe{
                        ((vas[1]+2)as *mut u16).write_volatile(1u16.to_le());
                    }
                    fence(Ordering::SeqCst);
                    // VIRTIO_F_NOTIFICATION_DATA was NOT negotiated. The
                    // write-only PCI notify value is queue index 0 (u16).
                    if let Some(port)=notify_register{
                        unsafe{(port as *mut u16).write_volatile(0u16.to_le());}
                        did_notify=true;
                    }
                    // Bounded synchronous QEMU-only wait for exactly one used
                    // completion. No interrupt installation, no unbounded wait.
                    for _ in 0..2_000_000u32{
                        if u16::from_le(unsafe{
                            ((vas[2]+2)as *const u16).read_volatile()
                        })!=0{break;}
                        core::hint::spin_loop();
                    }
                    fence(Ordering::SeqCst);
                    let used_idx=u16::from_le(unsafe{
                        ((vas[2]+2)as *const u16).read_volatile()
                    });
                    let used_head=u32::from_le(unsafe{
                        ((vas[2]+4)as *const u32).read_volatile()
                    });
                    let used_len=u32::from_le(unsafe{
                        ((vas[2]+8)as *const u32).read_volatile()
                    });
                    // Copy untrusted response under DMA-safe lifetime;
                    // device-writable response page remains exclusively
                    // allocated until full device reset confirmation.
                    let mut resp=[0u8;display::RESPONSE_BYTES];
                    if used_idx==1{
                        for (n,b)in resp.iter_mut().enumerate(){
                            *b=unsafe{
                                ((vas[4]+n as u64)as *const u8).read_volatile()
                            };
                        }
                        if let Ok(all)=display::validate_all(
                            layout.selected,used_idx,used_head,used_len,&resp
                        ){
                            completed=true;
                            display_info=Some(all.primary());
                            #[cfg(feature="qemu-virtio-gpu-dual-head-smoke")]
                            {scanouts_all=Some(all);}
                            serial::write_fmt(format_args!(
                                "WOLFOS_VIRTIO_GPU_SCANOUTS_OK enabled={} total={}\n",
                                all.enabled_count(),display::MAX_SCANOUTS,
                            ));
                        }
                    }
                    #[cfg(feature="qemu-virtio-gpu-edid-live-smoke")]
                    if completed{
                        if let Some(port)=notify_register{
                            match query_edid(&vas,&frames,port){
                                Ok(info)=>edid_info=Some(info),
                                Err(e)=>serial::write_fmt(format_args!(
                                    "WOLFOS_VIRTIO_GPU_EDID_LIVE_FAIL stage={e}\n"
                                )),
                            }
                        }
                    }
                    #[cfg(feature="qemu-virtio-gpu-dual-head-smoke")]
                    if let (Some(_),Some(port),Some(all),Some(first))=
                        (edid_info.as_ref(),notify_register,scanouts_all.as_ref(),display_info.as_ref()){
                        match dual_heads(&vas,&frames,port,layout.selected,all,first){
                            Ok(found)=>{
                                // The device configuration, for display-change
                                // events: on a page already mapped, or mapped
                                // here for the proof and unmapped after it.
                                let config=crate::virtio_gpu_device_mmio::CONFIG.load(Ordering::Acquire);
                                let (config_page,config_offset)=(config&!0xfff,config&0xfff);
                                let notify_physical=notify_mapping.map(|(_,p)|p);
                                let mut config_mapping=None;
                                let config_va=if config==0||!outside_ram(config_page,entries){
                                    None
                                }else if config_page==span.physical_page{
                                    Some(SLOT+config_offset)
                                }else if notify_physical==Some(config_page){
                                    Some(SLOT+mmio::PAGE_BYTES+config_offset)
                                }else{
                                    let va=VirtAddr::new(SLOT+2*mmio::PAGE_BYTES);
                                    let config_map=Page::<Size4KiB>::containing_address(va);
                                    let frame=PhysFrame::<Size4KiB>::containing_address(PhysAddr::new(config_page));
                                    match unsafe{mapper.map_to(config_map,frame,flags,&mut TableAllocator)}{
                                        Ok(flush)=>{
                                            flush.flush();
                                            config_mapping=Some(config_map);
                                            Some(va.as_u64()+config_offset)
                                        }
                                        Err(_)=>None,
                                    }
                                };
                                let mut heads_queue=crate::wolfdisplay_heads::Queue::new(
                                    &vas,&frames,port,layout.selected,4,large_backing,hhdm);
                                let result=match config_va{
                                    Some(config)=>crate::wolfdisplay_heads::present(
                                        &mut heads_queue,found.extended,
                                        crate::wolfdisplay_heads::Events{config},found.scanouts),
                                    None=>Err("device_config_unmapped"),
                                };
                                if let Some(config_map)=config_mapping{
                                    match mapper.unmap(config_map){
                                        Ok((frame,flush))=>{
                                            flush.flush();
                                            if frame.start_address().as_u64()!=config_page{
                                                serial::write_line("WOLFOS_WOLFDISPLAY_DRAW_FAIL stage=config_unmap");
                                            }
                                        }
                                        Err(_)=>serial::write_line("WOLFOS_WOLFDISPLAY_DRAW_FAIL stage=config_unmap"),
                                    }
                                }
                                match result{
                                    Ok(done)=>{drawn=Some(done);dual=Some(found);}
                                    Err(e)=>serial::write_fmt(format_args!(
                                        "WOLFOS_WOLFDISPLAY_DRAW_FAIL stage={e} commands={}\n",
                                        heads_queue.sent()
                                    )),
                                }
                            }
                            Err(e)=>serial::write_fmt(format_args!(
                                "WOLFOS_WOLFDISPLAY_DUAL_HEAD_FAIL stage={e}\n"
                            )),
                        }
                    }
                    #[cfg(feature="qemu-virtio-gpu-resource2d-smoke")]
                    if edid_info.is_some() {
                        if let Some(port)=notify_register {
                            #[cfg(feature="qemu-virtio-gpu-scanout-live-smoke")]
                            let scanout_ok=display_info.as_ref().is_some_and(|m|m.enabled==1);
                            #[cfg(not(feature="qemu-virtio-gpu-scanout-live-smoke"))]
                            let scanout_ok=true;
                            if !scanout_ok {
                                serial::write_line(
                                    "WOLFOS_VIRTIO_GPU_SCANOUT_FAIL stage=disabled_scanout"
                                );
                            } else {
                            #[cfg(any(feature="qemu-virtio-gpu-native-rollback-smoke",feature="qemu-virtio-gpu-desktop-scanout-smoke"))]
                            let facts=match (display_info.as_ref(),edid_info.as_ref()){
                                (Some(display),Some(edid))=>CatalogFacts{
                                    device_width:display.width,
                                    device_height:display.height,
                                    #[cfg(feature="qemu-virtio-gpu-native-rollback-smoke")]
                                    edid_mode_count:edid.modes,
                                    edid_refresh_millihz:edid.refresh_millihz,
                                    #[cfg(feature="qemu-virtio-gpu-native-rollback-smoke")]
                                    edid_geometries:edid.geometries,
                                    #[cfg(feature="qemu-virtio-gpu-native-rollback-smoke")]
                                    edid_geometry_len:edid.geometry_len,
                                },
                                _=>CatalogFacts::EMPTY,
                            };
                            #[cfg(feature="qemu-virtio-gpu-desktop-scanout-smoke")]
                            let outcome=present_desktop(
                                &vas,&frames,port,layout.selected,fb,facts
                            ).map(|evidence|{
                                desktop_entries=evidence.backing_entries;
                                desktop_used_idx=evidence.used_idx;
                                desktop_captures=evidence.captures;
                                // Attest first, catalog second. Every selectable
                                // mode here came from the host's own pixel
                                // proof, and the device/EDID data below can
                                // never authorize a switch.
                                desktop_catalog=true;
                                serial::write_fmt(format_args!(
                                    "WOLFOS_VIRTIO_GPU_DESKTOP_CATALOG_OK generation={} entries={} selectable={} attested=2 device_reported={} device_width={} device_height={} selected={}x{} selected_refresh={} second={}x{} device_claim={} edid_millihz={} edid_hz_request=rejected:{} applied_change_plan=none unattested_catalog=rejected:{} gpu_commands_sent=0\n",
                                    DESKTOP_GENERATION,evidence.entries,
                                    evidence.selectable,evidence.device_reported,
                                    evidence.device_width,evidence.device_height,
                                    evidence.automatic_width,evidence.automatic_height,
                                    evidence.refresh,
                                    evidence.second_width,evidence.second_height,
                                    evidence.device_claim,
                                    evidence.edid_millihz,
                                    wolfos_model::display_mode_catalog::CatalogError::
                                        RefreshNotProgrammable.label(),
                                    wolfos_model::display_mode_catalog::CatalogError::
                                        NoSelectableMode.label()
                                ));
                                serial::write_fmt(format_args!(
                                    "WOLFOS_VIRTIO_GPU_MODE_TX_OK generation={} token={:016x} from={}x{} to={}x{} deadline_ms={} deadline_clock={} verdict_elapsed_ms={} verdict_source={} readback={} state={} outcome={} restore={} window_enforced_by={} host_pixels_verified_by_kernel=0\n",
                                    DESKTOP_GENERATION,TX_TOKEN,
                                    evidence.tx_from_width,evidence.tx_from_height,
                                    evidence.tx_to_width,evidence.tx_to_height,
                                    evidence.tx_deadline_ms,
                                    if crate::hpet_clock::present(){"hpet"}else{"absent"},
                                    evidence.tx_elapsed_ms,evidence.tx_verdict_source,
                                    evidence.tx_readback,evidence.tx_state,
                                    evidence.tx_outcome,evidence.tx_restore,
                                    if crate::hpet_clock::present(){"guest"}else{"host"}
                                ));
                            });
                            #[cfg(not(feature="qemu-virtio-gpu-desktop-scanout-smoke"))]
                            #[cfg(feature="qemu-virtio-gpu-native-rollback-smoke")]
                            let outcome=query_resource2d(
                                &vas,&frames,port,layout.selected,facts
                            );
                            #[cfg(not(any(feature="qemu-virtio-gpu-desktop-scanout-smoke",feature="qemu-virtio-gpu-native-rollback-smoke")))]
                            let outcome=query_resource2d(
                                &vas,&frames,port,layout.selected
                            );
                            match outcome {
                                Ok(())=>resource_done=true,
                                Err(e)=>{
                                    #[cfg(feature="qemu-virtio-gpu-desktop-scanout-smoke")]
                                    {
                                        // The screen was not proven, so nothing
                                        // may be selectable: report the empty
                                        // catalog explicitly instead of leaving
                                        // the absence of evidence unstated.
                                        serial::write_fmt(format_args!(
                                            "WOLFOS_VIRTIO_GPU_DESKTOP_CATALOG_FAIL stage={e} entries=0 selectable=0 mode={}\n",
                                            wolfos_model::display_mode_catalog::CatalogError::
                                                NoSelectableMode.label()
                                        ));
                                        serial::write_fmt(format_args!(
                                            "WOLFOS_VIRTIO_GPU_DESKTOP_FAIL stage={e}\n"
                                        ));
                                    }
                                    #[cfg(not(feature="qemu-virtio-gpu-desktop-scanout-smoke"))]
                                    serial::write_fmt(format_args!(
                                        "WOLFOS_VIRTIO_GPU_RESOURCE2D_FAIL stage={e}\n"
                                    ));
                                }
                            }
                            }
                        }
                    }
                }
            }
        }
        // Even if the GPU rejects or never completes the command, ALWAYS
        // reset after handshake started. No early return after exposure.
        unsafe{st.write_volatile(0);}
        fence(Ordering::SeqCst);
        let mut status=unsafe{st.read_volatile()};
        let mut qenabled=rd16(off::QUEUE_ENABLE_OFFSET);
        for _ in 0..4096{
            if status==0&&qenabled==0{break;}
            core::hint::spin_loop();
            status=unsafe{st.read_volatile()};
            qenabled=rd16(off::QUEUE_ENABLE_OFFSET);
        }
        reset_confirmed=status==0&&qenabled==0;
        // VirtIO-GPU VGA compatibility returns on device reset, not on
        // SET_SCANOUT(resource_id=0). The host independently captures the
        // screen while all DMA frames are still exclusively owned.
        #[cfg(feature="qemu-virtio-gpu-scanout-reset-smoke")]
        if reset_confirmed&&resource_done{
            match await_host_capture("restored",b'R'){
                Ok(())=>reset_capture_ok=true,
                Err(e)=>serial::write_fmt(format_args!(
                    "WOLFOS_VIRTIO_GPU_SCANOUT_RESET_FAIL capture={e}\n"
                )),
            }
        }
    }

    // Unmap every PCI MMIO page, including a distinct notify-cap page.
    let mut notify_unmapped_ok=true;
    if let Some((notify_page,physical))=notify_mapping{
        match mapper.unmap(notify_page){
            Ok((frame,flush))=>{
                flush.flush();
                notify_unmapped_ok=frame.start_address().as_u64()==physical&&
                    mapper.translate_addr(notify_page.start_address()).is_none();
            }
            Err(_)=>{notify_unmapped_ok=false;}
        }
    }
    let Ok((unmapped,flush))=mapper.unmap(page)else{
        serial::write_line("WOLFOS_VIRTIO_GPU_DISPLAY_INFO_FAIL unmap");
        return false;
    };
    flush.flush();
    let unmapped_ok=mapped&&notify_unmapped_ok&&
        unmapped.start_address().as_u64()==span.physical_page&&
        mapper.translate_addr(target).is_none();

    // If queue addresses were exposed and reset is unproven, quarantine all
    // FRAMES PMM frames until QEMU teardown; never risk reuse while DMA live.
    let may_free=crate::virtio_gpu_controlq_tx_contract::may_release_frames(exposed, reset_confirmed);
    let mut released=0usize;
    let mut errors=0usize;
    if may_free{
        for f in frames[..acquired].iter().rev().copied(){
            if pmm::free_frame(f).is_ok(){released+=1;}else{errors+=1;}
        }
    }
    #[cfg(feature="qemu-virtio-gpu-dual-head-smoke")]
    if may_free {
        let (allocated, freed)=large_backing.release_after_reset();
        if allocated != 0 {
            serial::write_fmt(format_args!(
                "WOLFOS_WOLFDISPLAY_LARGE_BACKING frames_allocated={allocated} frames_released={freed} reset={}\n",
                u8::from(reset_confirmed)));
        }
        errors+=allocated-freed;
    }
    let after=pmm::statistics().allocated_frames;
    let balanced=acquired==FRAMES&&released==FRAMES&&errors==0&&after==baseline;
    #[cfg(feature="qemu-virtio-gpu-scanout-reset-smoke")]
    let reset_capture_proven=reset_capture_ok;
    #[cfg(not(feature="qemu-virtio-gpu-scanout-reset-smoke"))]
    let reset_capture_proven=true;
    #[cfg(all(feature="qemu-virtio-gpu-edid-live-smoke",not(feature="qemu-virtio-gpu-dual-head-smoke")))]
    let edid_ok=edid_info.is_some();
    #[cfg(feature="qemu-virtio-gpu-dual-head-smoke")]
    let edid_ok=edid_info.is_some()&&dual.is_some();
    #[cfg(not(feature="qemu-virtio-gpu-edid-live-smoke"))]
    let edid_ok=true;
    #[cfg(feature="qemu-virtio-gpu-resource2d-smoke")]
    let resource_ok=resource_done;
    #[cfg(not(feature="qemu-virtio-gpu-resource2d-smoke"))]
    let resource_ok=true;
    if !preflight||!addresses_ok||!zeroed||!exposed||!did_notify||
        !completed||!edid_ok||!resource_ok||!reset_confirmed||!balanced||
        !unmapped_ok||!reset_capture_proven{
        serial::write_fmt(format_args!(
            "WOLFOS_VIRTIO_GPU_DISPLAY_INFO_FAIL preflight={} alloc={} released={} quarantined={} exposed={} notified={} completed={} reset={} map={} balanced={}\n",
            preflight,acquired,released,acquired-released,exposed,
            did_notify,completed,reset_confirmed,unmapped_ok,balanced
        ));
        return false;
    }
    let Some(mode)=display_info else{
        serial::write_line("WOLFOS_VIRTIO_GPU_DISPLAY_INFO_FAIL response_missing");
        return false;
    };
    serial::write_fmt(format_args!(
        "WOLFOS_VIRTIO_GPU_DISPLAY_INFO_OK req=256 resp=4353 used_idx=1 used_head=0 used_len=408 scanout0_enabled={} width={} height={} notify_writes=1 driver_ok=15 reset=0 queue_disabled=1 frames_allocated={} frames_released={} response_dma_verified=1 pmm_leak=0 qemu_only=1\n",
        mode.enabled,mode.width,mode.height,FRAMES,FRAMES
    ));
    // Each GET_EDID is one more notify; the dual-head proof sends two.
    #[cfg(all(feature="qemu-virtio-gpu-edid-live-smoke",not(feature="qemu-virtio-gpu-dual-head-smoke")))]
    let notify_writes=2;
    #[cfg(feature="qemu-virtio-gpu-dual-head-smoke")]
    let notify_writes=3;
    #[cfg(feature="qemu-virtio-gpu-edid-live-smoke")]
    if let Some(edid)=edid_info{
        if !report_display_scale(mode.width, mode.height, mode.enabled == 1, &edid.base_edid) {
            serial::write_line("WOLFOS_VIRTIO_GPU_EDID_LIVE_FAIL scale_edid");
            return false;
        }
        let manufacturer = edid.monitor.manufacturer.as_ref()
            .and_then(|code| core::str::from_utf8(code).ok()).unwrap_or("unknown");
        serial::write_fmt(format_args!(
            "WOLFOS_VIRTIO_GPU_MONITOR_ID scanout=0 manufacturer={} product={:04x}\n",
            manufacturer, edid.monitor.product_code,
        ));
        if let Some(name) = edid.monitor.display_name() {
            serial::write_fmt(format_args!(
                "WOLFOS_VIRTIO_GPU_MONITOR_NAME scanout=0 name={}\n", name,
            ));
        }
        serial::write_fmt(format_args!(
            "WOLFOS_VIRTIO_GPU_EDID_LIVE_OK scanout=0 edid_size={} modes={} preferred_width={} preferred_height={} refresh_millihz={} gpu_timing_proof_required=1 mode_writes=0 used_idx=2 used_head=0 used_len=1056 fence_verified=1 negotiated_edid=1 notify_writes={} driver_ok=15 reset=0 queue_disabled=1 frames_allocated={} frames_released={} pmm_leak=0 qemu_only=1\n",
            edid.size,edid.modes,edid.width,edid.height,edid.refresh_millihz,notify_writes,FRAMES,FRAMES
        ));
    }
    #[cfg(feature="qemu-virtio-gpu-dual-head-smoke")]
    if let Some(found)=dual{
        let monitor=found.edid.monitor;
        let manufacturer=monitor.manufacturer.as_ref()
            .and_then(|code|core::str::from_utf8(code).ok()).unwrap_or("unknown");
        serial::write_fmt(format_args!(
            "WOLFOS_WOLFDISPLAY_HEAD scanout=1 device_scanouts={} enabled={} width={} height={} edid_size={} modes={} preferred_width={} preferred_height={} refresh_millihz={} manufacturer={} product={:04x} used_idx=3 used_len=1056 mode_writes=0\n",
            found.scanouts,found.second.enabled,found.second.width,found.second.height,
            found.edid.size,found.edid.modes,found.edid.width,found.edid.height,
            found.edid.refresh_millihz,manufacturer,monitor.product_code,
        ));
        let [a,b]=found.extended;
        let (e,m)=(found.extended_bounds,found.mirrored_bounds);
        serial::write_fmt(format_args!(
            "WOLFOS_WOLFDISPLAY_LAYOUT outputs=2 primary={} extended0={},{},{}x{} extended1={},{},{}x{} extended_bounds={}x{} mirrored_bounds={}x{} pointer_to={}:{},{} drawn={}\n",
            found.primary,a.x,a.y,a.w,a.h,b.x,b.y,b.w,b.h,e.w,e.h,m.w,m.h,
            found.crossed.0,found.crossed.1,found.crossed.2,u8::from(drawn.is_some()),
        ));
    }
    #[cfg(feature="qemu-virtio-gpu-dual-head-smoke")]
    if let Some(done)=drawn{
        serial::write_fmt(format_args!(
            "WOLFOS_WOLFDISPLAY_DRAWN heads=2 resources={} width=1024 height=768 pixels={} commands={} captures={} extended=1 mirrored=1 display_changes={} generation={} scanouts_disabled=2 resources_released={} frames_allocated={FRAMES} frames_released={FRAMES}\n",
            done.resources,done.pixels,done.commands,done.captures,done.changes,done.generation,done.resources,
        ));
    }
    #[cfg(all(feature="qemu-virtio-gpu-resource2d-smoke",
              not(feature="qemu-virtio-gpu-attach-backing-smoke")))]
    if resource_done {
        serial::write_line(
            "WOLFOS_VIRTIO_GPU_RESOURCE2D_OK resource_id=1 format=2 width=64 height=64 create_type=257 unref_type=258 response_type=4352 used_idx=4 used_head=0 used_len=24 fences_verified=2 notify_writes=4 scanout_writes=0 attach_backing=0 reset=0 queue_disabled=1 frames_allocated=5 frames_released=5 pmm_leak=0 qemu_only=1"
        );
    }
    #[cfg(all(feature="qemu-virtio-gpu-attach-backing-smoke",
              not(feature="qemu-virtio-gpu-transfer2d-smoke")))]
    if resource_done {
        serial::write_line(
            "WOLFOS_VIRTIO_GPU_ATTACH_BACKING_OK resource_id=1 format=2 width=64 height=64 create_type=257 attach_type=262 detach_type=263 unref_type=258 response_type=4352 used_idx=6 used_head=0 used_len=24 fences_verified=4 notify_writes=6 backing_entries=4 backing_bytes=16384 pages_zeroed=4 attach_ack=1 detach_ack=1 unref_ack=1 transfer_writes=0 scanout_writes=0 reset=0 queue_disabled=1 frames_allocated=9 frames_released=9 pmm_leak=0 qemu_only=1"
        );
    }
    #[cfg(all(feature="qemu-virtio-gpu-transfer2d-smoke",
              not(feature="qemu-virtio-gpu-scanout-live-smoke")))]
    if resource_done {
        serial::write_line(
            "WOLFOS_VIRTIO_GPU_TRANSFER2D_OK resource_id=1 format=2 width=64 height=64 create_type=257 attach_type=262 transfer_type=261 detach_type=263 unref_type=258 response_type=4352 used_idx=7 used_head=0 used_len=24 fences_verified=5 notify_writes=7 backing_entries=4 backing_bytes=16384 pattern_nonzero_bytes=16384 guest_pattern_verified=2 transfer_ack=1 detach_ack=1 unref_ack=1 host_readback=0 scanout_writes=0 reset=0 queue_disabled=1 frames_allocated=9 frames_released=9 pmm_leak=0 qemu_only=1"
        );
    }
    #[cfg(all(feature="qemu-virtio-gpu-scanout-live-smoke",
              not(feature="qemu-virtio-gpu-native-rollback-smoke"),
              not(feature="qemu-virtio-gpu-desktop-scanout-smoke")))]
    if resource_done {
        serial::write_line(
            "WOLFOS_VIRTIO_GPU_SCANOUT_OK resource_id=1 format=2 width=64 height=64 create_type=257 attach_type=262 transfer_type=261 set_type=259 flush_type=260 clear_type=259 detach_type=263 unref_type=258 response_type=4352 used_idx=10 used_head=0 used_len=24 fences_verified=8 notify_writes=10 backing_entries=4 backing_bytes=16384 guest_pattern_verified=2 set_ack=1 flush_ack=1 clear_ack=1 detach_ack=1 unref_ack=1 capture_acks=3 host_pixels_verified_by_kernel=0 reset=0 queue_disabled=1 frames_allocated=9 frames_released=9 pmm_leak=0 qemu_only=1"
        );
    }
    #[cfg(all(feature="qemu-virtio-gpu-scanout-reset-smoke",
              not(feature="qemu-virtio-gpu-native-rollback-smoke"),
              not(feature="qemu-virtio-gpu-desktop-scanout-smoke")))]
    if resource_done&&reset_capture_ok{
        serial::write_line(
            "WOLFOS_VIRTIO_GPU_SCANOUT_RESET_OK reset_to_vga_ack=1 capture_acks=4 geometry_and_pixels_verified_by_kernel=0 reset=0 queue_disabled=1 frames_allocated=9 frames_released=9 pmm_leak=0 qemu_only=1"
        );
    }
    #[cfg(feature="qemu-virtio-gpu-desktop-scanout-smoke")]
    if resource_done&&reset_capture_ok&&desktop_catalog{
        // Every count here is the driver's own control-queue accounting; the
        // host validates the exact values against its own capture sequence.
        let fences=desktop_used_idx.saturating_sub(2);
        serial::write_fmt(format_args!(
            "WOLFOS_VIRTIO_GPU_DESKTOP_SCANOUT_OK resource_id=1 width=1024 height=768 format=2 create_type=257 attach_type=262 transfer_type=261 set_type=259 flush_type=260 clear_type=259 detach_type=263 unref_type=258 response_type=4352 used_idx={} used_head=0 used_len=24 fences_verified={} notify_writes={} backing_entries={} backing_bytes=3145728 transfer_bands=12 band_rows=64 alt=1024x384 alt_bands=6 pixels=786432 guest_copy_verified=1 host_pixels_verified_by_kernel=0 capture_acks={} reset_to_vga_ack=1 reset=0 queue_disabled=1 frames_allocated={FRAMES} frames_released={FRAMES} pmm_leak=0 qemu_only=1\n",
            desktop_used_idx,fences,desktop_used_idx,desktop_entries,desktop_captures
        ));
    }
    #[cfg(feature="qemu-virtio-gpu-native-rollback-smoke")]
    if resource_done&&reset_capture_ok{
        serial::write_line(
            "WOLFOS_VIRTIO_GPU_NATIVE_ROLLBACK_OK resource_id=1 width_before=64 width_changed=32 width_restored=64 height_before=64 height_changed=32 height_restored=64 set_type=259 flush_type=260 response_type=4352 used_idx=14 used_head=0 used_len=24 fences_verified=12 notify_writes=14 guest_pattern_verified=2 native_switch_acks=4 reset_to_vga_ack=1 capture_acks=7 host_pixels_verified_by_kernel=0 reset=0 queue_disabled=1 frames_allocated=9 frames_released=9 pmm_leak=0 qemu_only=1"
        );
    }
    true
}
