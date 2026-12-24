//! Pure VirtIO-GPU 1.2 GET_DISPLAY_INFO response contract.
//! One 24-byte request, one 408-byte response, split ring with 2 descriptors.
//! The original validators read scanout 0 only. The `validate_all` /
//! `validate_index_fenced_all` pair applies the same header checks and the
//! same per-entry rules to all sixteen scanouts, so a multi-monitor stage
//! can enumerate enabled scanouts without trusting a response whose later
//! entries are malformed. The live QEMU path validates all scanouts and
//! still consumes scanout 0 (`primary()`); driving a second head awaits
//! a QEMU multi-head acceptance proof. `x`/`y`
//! positioning, `flags` bits and overlap between enabled rects are NOT
//! validated here (inherited legacy semantics): the future consumer
//! must bound them before compositing. Rectangles whose far edge wraps
//! (`x + width` / `y + height` overflow) ARE refused for every entry.
pub const REQUEST_BYTES:usize=24;
pub const MAX_SCANOUTS:usize=16;
pub const HEADER_BYTES:usize=24;
pub const ENTRY_BYTES:usize=24;
pub const RESPONSE_BYTES:usize=HEADER_BYTES+MAX_SCANOUTS*ENTRY_BYTES;
pub const CMD_GET_DISPLAY_INFO:u32=0x0100;
pub const RESP_OK_DISPLAY_INFO:u32=0x1101;
pub const QUEUE_SIZE_MIN:u16=2;
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct DisplayOne {
    pub x:u32,pub y:u32,pub width:u32,pub height:u32,
    pub enabled:u32,pub flags:u32,
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Error{
    QueueTooSmall,BadUsedIndex,BadUsedHead,BadUsedLength,
    BadResponseType,BadResponseFlags,BadDimensions,BadEnabled,
    // Only the fenced readback, built for the desktop scanout, checks one.
    #[cfg(any(test,feature="qemu-virtio-gpu-desktop-scanout-smoke"))]
    BadFence,
}
fn u32le(bytes:&[u8;RESPONSE_BYTES],offset:usize)->u32{
    u32::from_le_bytes([
        bytes[offset],bytes[offset+1],bytes[offset+2],bytes[offset+3]
    ])
}
fn entry(response:&[u8;RESPONSE_BYTES],index:usize)->DisplayOne{
    // Invariant: every caller passes 0 or an index from 0..MAX_SCANOUTS,
    // so the highest field read ends at RESPONSE_BYTES-1. RESPONSE_BYTES
    // is derived from these constants, so the bound cannot desync.
    debug_assert!(index<MAX_SCANOUTS);
    let base=HEADER_BYTES+index*ENTRY_BYTES;
    DisplayOne{
        x:u32le(response,base),y:u32le(response,base+4),
        width:u32le(response,base+8),height:u32le(response,base+12),
        enabled:u32le(response,base+16),flags:u32le(response,base+20),
    }
}
fn validate_entry(info:&DisplayOne)->Result<(),Error>{
    if info.enabled>1{return Err(Error::BadEnabled);}
    if info.width>16384 || info.height>16384{
        return Err(Error::BadDimensions);
    }
    if info.enabled==1 && (info.width==0 || info.height==0){
        return Err(Error::BadDimensions);
    }
    // A rect whose far edge wraps u32 can never be composited safely.
    if info.x.checked_add(info.width).is_none()
        || info.y.checked_add(info.height).is_none(){
        return Err(Error::BadDimensions);
    }
    Ok(())
}
fn check_plain_header(selected:u16,used_idx:u16,head:u32,written:u32,
    response:&[u8;RESPONSE_BYTES])->Result<(),Error>{
    if selected<QUEUE_SIZE_MIN{return Err(Error::QueueTooSmall);}
    if used_idx!=1{return Err(Error::BadUsedIndex);}
    if head!=0{return Err(Error::BadUsedHead);}
    if written!=RESPONSE_BYTES as u32{return Err(Error::BadUsedLength);}
    if u32le(response,0)!=RESP_OK_DISPLAY_INFO{
        return Err(Error::BadResponseType);
    }
    // No FENCE or INFO_RING_IDX requested; QEMU reply should be plain.
    if u32le(response,4)!=0{return Err(Error::BadResponseFlags);}
    Ok(())
}
// Legacy scanout-0 API retained for contract completeness and host
// tests; the live path uses validate_all / validate_index_fenced_all.
#[cfg(test)]
pub fn validate(selected:u16,used_idx:u16,head:u32,written:u32,
    response:&[u8;RESPONSE_BYTES])->Result<DisplayOne,Error>{
    check_plain_header(selected,used_idx,head,written,response)?;
    let info=entry(response,0);
    validate_entry(&info)?;
    Ok(info)
}

/// All sixteen scanout entries of one GET_DISPLAY_INFO response. Parsing
/// is all-or-nothing: one malformed entry refuses the whole response, so
/// enumeration can never act on a partially trusted reply. A disabled
/// entry is a disconnected/headless scanout, not an error. The live
/// path consumes `primary()`/`enabled_count()`; full enumeration
/// accessors are exercised by host contract tests until the
/// multi-head consumer lands.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct DisplayInfoAll{
    entries:[DisplayOne;MAX_SCANOUTS],
}
impl DisplayInfoAll{
    #[cfg(test)]
    pub fn entries(&self)->&[DisplayOne;MAX_SCANOUTS]{&self.entries}
    #[cfg(test)]
    pub fn entry(&self,index:usize)->Option<DisplayOne>{
        self.entries.get(index).copied()
    }
    pub fn primary(&self)->DisplayOne{self.entries[0]}
    pub fn enabled_count(&self)->usize{
        self.entries.iter().filter(|e|e.enabled==1).count()
    }
    #[cfg(test)]
    pub fn enabled_indices(&self)->[Option<u8>;MAX_SCANOUTS]{
        let mut out=[None;MAX_SCANOUTS];
        for (i,e) in self.entries.iter().enumerate(){
            if e.enabled==1{out[i]=Some(i as u8);}
        }
        out
    }
}
fn validate_entries(response:&[u8;RESPONSE_BYTES])->Result<DisplayInfoAll,Error>{
    let mut entries=[DisplayOne{x:0,y:0,width:0,height:0,enabled:0,flags:0};MAX_SCANOUTS];
    for (index,slot) in entries.iter_mut().enumerate(){
        let info=entry(response,index);
        validate_entry(&info)?;
        *slot=info;
    }
    Ok(DisplayInfoAll{entries})
}
/// Plain (unfenced) all-scanout validation with the same header gates as
/// `validate`, applied to every entry. Consumed live by the
/// GET_DISPLAY_INFO stage.
pub fn validate_all(selected:u16,used_idx:u16,head:u32,written:u32,
    response:&[u8;RESPONSE_BYTES])->Result<DisplayInfoAll,Error>{
    check_plain_header(selected,used_idx,head,written,response)?;
    validate_entries(response)
}
#[cfg(any(test, feature = "qemu-virtio-gpu-desktop-scanout-smoke"))]
fn u64le(bytes:&[u8;RESPONSE_BYTES],offset:usize)->u64{
    u64::from_le_bytes([
        bytes[offset],bytes[offset+1],bytes[offset+2],bytes[offset+3],
        bytes[offset+4],bytes[offset+5],bytes[offset+6],bytes[offset+7],
    ])
}

/// A later GET_DISPLAY_INFO is a real readback: the used index is this
/// request's own command index (not 1) and the fence must echo this request.
/// Without that binding an old completion could be read as "the device really
/// switched to the new geometry".
#[cfg(any(test, feature = "qemu-virtio-gpu-desktop-scanout-smoke"))]
fn check_fenced_header(
    expected:u16,selected:u16,used_idx:u16,head:u32,written:u32,
    response:&[u8;RESPONSE_BYTES],fence:u64,
)->Result<(),Error>{
    if selected<QUEUE_SIZE_MIN{return Err(Error::QueueTooSmall);}
    if expected<QUEUE_SIZE_MIN||used_idx!=expected{
        return Err(Error::BadUsedIndex);
    }
    if head!=0{return Err(Error::BadUsedHead);}
    if written!=RESPONSE_BYTES as u32{return Err(Error::BadUsedLength);}
    if u32le(response,0)!=RESP_OK_DISPLAY_INFO{
        return Err(Error::BadResponseType);
    }
    if u32le(response,4)!=1{return Err(Error::BadResponseFlags);}
    if fence==0||u64le(response,8)!=fence{return Err(Error::BadFence);}
    Ok(())
}
// Legacy scanout-0 API retained for contract completeness and host
// tests; the live desktop chain uses validate_index_fenced_all.
#[cfg(any(test, feature = "qemu-virtio-gpu-desktop-scanout-smoke"))]
#[cfg(any(
    test,
    all(
        feature = "qemu-virtio-gpu-display-info-smoke",
        not(feature = "qemu-virtio-gpu-desktop-scanout-smoke"),
    ),
))]
pub fn validate_index_fenced(
    expected:u16,selected:u16,used_idx:u16,head:u32,written:u32,
    response:&[u8;RESPONSE_BYTES],fence:u64,
)->Result<DisplayOne,Error>{
    check_fenced_header(expected,selected,used_idx,head,written,response,fence)?;
    let info=entry(response,0);
    validate_entry(&info)?;
    Ok(info)
}

/// Fence-bound all-scanout readback: same index/fence binding as
/// `validate_index_fenced`, plus every entry validated. A mode switch
/// readback for scanout 0 therefore cannot pass on a response whose
/// other scanouts are malformed.
#[cfg(any(test, feature = "qemu-virtio-gpu-desktop-scanout-smoke"))]
pub fn validate_index_fenced_all(
    expected:u16,selected:u16,used_idx:u16,head:u32,written:u32,
    response:&[u8;RESPONSE_BYTES],fence:u64,
)->Result<DisplayInfoAll,Error>{
    check_fenced_header(expected,selected,used_idx,head,written,response,fence)?;
    validate_entries(response)
}

#[cfg(test)]
mod tests{
    use super::*;
    fn good()->[u8;RESPONSE_BYTES]{
        let mut r=[0u8;RESPONSE_BYTES];
        r[..4].copy_from_slice(&RESP_OK_DISPLAY_INFO.to_le_bytes());
        r[32..36].copy_from_slice(&1024u32.to_le_bytes());
        r[36..40].copy_from_slice(&768u32.to_le_bytes());
        r[40..44].copy_from_slice(&1u32.to_le_bytes());r
    }
    fn check(r:&[u8;RESPONSE_BYTES])->Result<DisplayOne,Error>{
        validate(256,1,0,RESPONSE_BYTES as u32,r)
    }
    #[test] fn exact_virtio_response_layout(){
        assert_eq!(REQUEST_BYTES,24);
        assert_eq!(RESPONSE_BYTES,408);
        assert_eq!(check(&good()).unwrap().width,1024);
    }
    #[test] fn accepts_valid_but_disabled_headless_scanout(){
        let mut r=good();r[32..44].fill(0);
        let x=check(&r).unwrap();assert_eq!(x.enabled,0);
    }
    #[test] fn refuses_missing_completion(){
        assert_eq!(validate(256,0,0,408,&good()),Err(Error::BadUsedIndex));
        assert_eq!(validate(256,2,0,408,&good()),Err(Error::BadUsedIndex));
        assert_eq!(validate(256,u16::MAX,0,408,&good()),Err(Error::BadUsedIndex));
    }
    #[test] fn refuses_wrong_head_or_size(){
        assert_eq!(validate(256,1,1,408,&good()),Err(Error::BadUsedHead));
        assert_eq!(validate(256,1,0,24,&good()),Err(Error::BadUsedLength));
        assert_eq!(validate(256,1,0,409,&good()),Err(Error::BadUsedLength));
        assert_eq!(validate(256,1,0,u32::MAX,&good()),Err(Error::BadUsedLength));
        assert_eq!(validate(1,1,0,408,&good()),Err(Error::QueueTooSmall));
    }
    #[test] fn refuses_wrong_response_type_or_flags(){
        let mut r=good();r[..4].copy_from_slice(&0x1200u32.to_le_bytes());
        assert_eq!(check(&r),Err(Error::BadResponseType));
        let mut r=good();r[4]=1;
        assert_eq!(check(&r),Err(Error::BadResponseFlags));
    }
    #[test] fn refuses_nonsensical_scanout_state(){
        let mut r=good();r[40]=2;assert_eq!(check(&r),Err(Error::BadEnabled));
        let mut r=good();r[32..36].fill(0);
        assert_eq!(check(&r),Err(Error::BadDimensions));
        let mut r=good();r[32..36].copy_from_slice(&65535u32.to_le_bytes());
        assert_eq!(check(&r),Err(Error::BadDimensions));
    }

    fn fenced(width:u32,height:u32,fence:u64)->[u8;RESPONSE_BYTES]{
        let mut r=[0u8;RESPONSE_BYTES];
        r[..4].copy_from_slice(&RESP_OK_DISPLAY_INFO.to_le_bytes());
        r[4..8].copy_from_slice(&1u32.to_le_bytes());
        r[8..16].copy_from_slice(&fence.to_le_bytes());
        r[32..36].copy_from_slice(&width.to_le_bytes());
        r[36..40].copy_from_slice(&height.to_le_bytes());
        r[40..44].copy_from_slice(&1u32.to_le_bytes());
        r
    }

    #[test]
    fn a_fenced_readback_is_bound_to_its_own_index_and_fence(){
        let r=fenced(1024,384,0x574f4c46);
        let read=validate_index_fenced(35,64,35,0,RESPONSE_BYTES as u32,&r,0x574f4c46)
            .unwrap();
        assert_eq!((read.width,read.height),(1024,384));
        assert_eq!(read.enabled,1);
    }

    #[test]
    fn a_readback_cannot_be_satisfied_by_a_stale_or_forged_completion(){
        let r=fenced(1024,768,0x574f4c46);
        // Another request's index.
        assert_eq!(
            validate_index_fenced(35,64,34,0,RESPONSE_BYTES as u32,&r,0x574f4c46),
            Err(Error::BadUsedIndex)
        );
        // The first command's index is not a later readback.
        assert_eq!(
            validate_index_fenced(1,64,1,0,RESPONSE_BYTES as u32,&r,0x574f4c46),
            Err(Error::BadUsedIndex)
        );
        // A missing or different fence.
        assert_eq!(
            validate_index_fenced(35,64,35,0,RESPONSE_BYTES as u32,&r,0x574f4c47),
            Err(Error::BadFence)
        );
        assert_eq!(
            validate_index_fenced(35,64,35,0,RESPONSE_BYTES as u32,&r,0),
            Err(Error::BadFence)
        );
        // No fence flag at all.
        let mut plain=r;
        plain[4..8].fill(0);
        assert_eq!(
            validate_index_fenced(35,64,35,0,RESPONSE_BYTES as u32,&plain,0x574f4c46),
            Err(Error::BadResponseFlags)
        );
        // Wrong length, head, type, or a bogus geometry.
        assert_eq!(
            validate_index_fenced(35,64,35,0,24,&r,0x574f4c46),
            Err(Error::BadUsedLength)
        );
        assert_eq!(
            validate_index_fenced(35,64,35,1,RESPONSE_BYTES as u32,&r,0x574f4c46),
            Err(Error::BadUsedHead)
        );
        let mut wrong_type=r;
        wrong_type[..4].copy_from_slice(&0x1100u32.to_le_bytes());
        assert_eq!(
            validate_index_fenced(35,64,35,0,RESPONSE_BYTES as u32,&wrong_type,0x574f4c46),
            Err(Error::BadResponseType)
        );
        assert_eq!(
            validate_index_fenced(35,64,35,0,RESPONSE_BYTES as u32,
                &fenced(0,384,0x574f4c46),0x574f4c46),
            Err(Error::BadDimensions)
        );
        assert_eq!(
            validate_index_fenced(35,64,35,0,RESPONSE_BYTES as u32,
                &fenced(70000,384,0x574f4c46),0x574f4c46),
            Err(Error::BadDimensions)
        );
    }

    fn set_entry(r:&mut [u8;RESPONSE_BYTES],index:usize,x:u32,width:u32,
        height:u32,enabled:u32){
        let b=HEADER_BYTES+index*ENTRY_BYTES;
        r[b..b+4].copy_from_slice(&x.to_le_bytes());
        r[b+8..b+12].copy_from_slice(&width.to_le_bytes());
        r[b+12..b+16].copy_from_slice(&height.to_le_bytes());
        r[b+16..b+20].copy_from_slice(&enabled.to_le_bytes());
    }
    fn check_all(r:&[u8;RESPONSE_BYTES])->Result<DisplayInfoAll,Error>{
        validate_all(256,1,0,RESPONSE_BYTES as u32,r)
    }

    #[test] fn all_scanouts_enumerate_enabled_monitors_only(){
        let mut r=good();
        set_entry(&mut r,1,1024,1920,1080,1);
        set_entry(&mut r,3,0,1280,720,0);
        let all=check_all(&r).unwrap();
        assert_eq!(all.enabled_count(),2);
        assert_eq!(all.primary().width,1024);
        assert_eq!(all.entry(1).unwrap().height,1080);
        assert_eq!(all.entry(1).unwrap().x,1024);
        // Disabled scanouts are enumerated but never counted enabled.
        assert_eq!(all.entry(3).unwrap().enabled,0);
        assert_eq!(all.entry(15).unwrap().enabled,0);
        assert_eq!(all.entry(16),None);
        let indices=all.enabled_indices();
        assert_eq!(indices[0],Some(0));
        assert_eq!(indices[1],Some(1));
        assert_eq!(indices[2],None);
        assert_eq!(indices[3],None);
        // Scanout-0 view is exactly the legacy validator's result.
        assert_eq!(all.primary(),validate(256,1,0,408,&r).unwrap());
        assert_eq!(all.entries().len(),MAX_SCANOUTS);
    }

    #[test] fn all_disabled_is_headless_not_an_error(){
        let mut r=good();r[24..].fill(0);
        let all=check_all(&r).unwrap();
        assert_eq!(all.enabled_count(),0);
        assert_eq!(all.enabled_indices(),[None;MAX_SCANOUTS]);
    }

    #[test] fn one_malformed_later_scanout_refuses_the_whole_reply(){
        // Bad enabled value in the LAST entry.
        let mut r=good();set_entry(&mut r,15,0,800,600,2);
        assert_eq!(check_all(&r),Err(Error::BadEnabled));
        // Oversized dimensions in a middle entry.
        let mut r=good();set_entry(&mut r,7,0,16385,600,1);
        assert_eq!(check_all(&r),Err(Error::BadDimensions));
        // Enabled with a zero dimension in scanout 3.
        let mut r=good();set_entry(&mut r,3,0,0,600,1);
        assert_eq!(check_all(&r),Err(Error::BadDimensions));
        // The legacy scanout-0 validator cannot see these faults; that
        // blindness is exactly what the all-scanout gate closes.
        assert!(validate(256,1,0,408,&r).is_ok());
    }

    #[test] fn all_scanout_header_checks_match_the_single_entry_gate(){
        let mut r=good();r[..4].copy_from_slice(&0x1200u32.to_le_bytes());
        assert_eq!(check_all(&r),Err(Error::BadResponseType));
        let mut r=good();r[4]=1;
        assert_eq!(check_all(&r),Err(Error::BadResponseFlags));
        assert_eq!(validate_all(256,0,0,408,&good()),Err(Error::BadUsedIndex));
        assert_eq!(validate_all(1,1,0,408,&good()),Err(Error::QueueTooSmall));
        assert_eq!(validate_all(256,1,1,408,&good()),Err(Error::BadUsedHead));
        assert_eq!(validate_all(256,1,0,407,&good()),Err(Error::BadUsedLength));
    }

    #[test] fn later_entry_fields_are_read_from_their_own_offsets(){
        // Distinct sentinel in every field of the LAST entry: any offset
        // permutation in entry() for index>0 breaks whole-struct equality.
        let mut r=good();
        let b=HEADER_BYTES+15*ENTRY_BYTES;
        for (off,val) in [(0,0x1111_1111u32),(4,0x2222_2222),(8,640),(12,480),
            (16,1),(20,0x8000_0001)]{
            r[b+off..b+off+4].copy_from_slice(&val.to_le_bytes());
        }
        set_entry(&mut r,1,1024,1920,1080,1);
        let all=check_all(&r).unwrap();
        assert_eq!(all.entry(15).unwrap(),DisplayOne{
            x:0x1111_1111,y:0x2222_2222,width:640,height:480,enabled:1,
            flags:0x8000_0001});
        assert_eq!(all.entry(1).unwrap().width,1920);
        assert_eq!(all.entry(1).unwrap().height,1080);
    }

    #[test] fn wrapping_rect_far_edge_is_refused_and_enabled_precedence_holds(){
        // x+width wraps u32 on a later scanout: all-scanout refuses.
        let mut r=good();set_entry(&mut r,2,u32::MAX,2,600,1);
        assert_eq!(check_all(&r),Err(Error::BadDimensions));
        let mut r=good();set_entry(&mut r,2,0,600,2,1);
        let yb=HEADER_BYTES+2*ENTRY_BYTES+4;
        r[yb..yb+4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(check_all(&r),Err(Error::BadDimensions));
        // enabled>1 wins over oversized dimensions (legacy precedence).
        let mut r=good();set_entry(&mut r,4,0,70000,70000,2);
        assert_eq!(check_all(&r),Err(Error::BadEnabled));
        assert_eq!(check(&good()),Ok(DisplayOne{x:0,y:0,width:1024,height:768,enabled:1,flags:0}));
    }

    #[test] fn fenced_all_scanout_readback_keeps_fence_and_index_binding(){
        let mut r=fenced(1024,384,0x574f4c46);
        set_entry(&mut r,1,1024,1024,384,1);
        let all=validate_index_fenced_all(35,64,35,0,RESPONSE_BYTES as u32,
            &r,0x574f4c46).unwrap();
        assert_eq!(all.enabled_count(),2);
        assert_eq!(all.primary(),validate_index_fenced(35,64,35,0,408,&r,0x574f4c46).unwrap());
        // Stale index, bad fence and a malformed later entry all refuse.
        assert_eq!(validate_index_fenced_all(35,64,34,0,408,&r,0x574f4c46),
            Err(Error::BadUsedIndex));
        assert_eq!(validate_index_fenced_all(35,64,35,0,408,&r,0xdead),
            Err(Error::BadFence));
        let mut bad=r;set_entry(&mut bad,2,0,10,10,3);
        assert_eq!(validate_index_fenced_all(35,64,35,0,408,&bad,0x574f4c46),
            Err(Error::BadEnabled));
        // Every remaining fenced header gate on the _all entry point.
        assert_eq!(validate_index_fenced_all(35,1,35,0,408,&r,0x574f4c46),
            Err(Error::QueueTooSmall));
        assert_eq!(validate_index_fenced_all(1,64,1,0,408,&r,0x574f4c46),
            Err(Error::BadUsedIndex));
        assert_eq!(validate_index_fenced_all(35,64,35,1,408,&r,0x574f4c46),
            Err(Error::BadUsedHead));
        assert_eq!(validate_index_fenced_all(35,64,35,0,24,&r,0x574f4c46),
            Err(Error::BadUsedLength));
        assert_eq!(validate_index_fenced_all(35,64,35,0,408,&r,0),
            Err(Error::BadFence));
        let mut wrong_type=r;wrong_type[..4].copy_from_slice(&0x1100u32.to_le_bytes());
        assert_eq!(validate_index_fenced_all(35,64,35,0,408,&wrong_type,0x574f4c46),
            Err(Error::BadResponseType));
        let mut plain=r;plain[4..8].fill(0);
        assert_eq!(validate_index_fenced_all(35,64,35,0,408,&plain,0x574f4c46),
            Err(Error::BadResponseFlags));
    }
}
