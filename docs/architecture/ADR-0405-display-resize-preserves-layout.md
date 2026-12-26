# ADR-0405: Resize attached outputs without detaching their identity

A display geometry change is not a connector removal. Detaching and
reattaching the head unnecessarily reassigns the primary display and
discards a user's valid placement. Layout now resizes an attached
connector transactionally: validate geometry first, retain identity
and primary, keep coordinates when the rectangles are disjoint and
connected, otherwise fall back to the existing safe top-aligned row.
Mirror mode recalculates the common viewport. Invalid and unchanged
requests do not advance the generation. Detach also checks overlap
before accepting its gap-closing placement.

The QEMU display-change proof uses resize for an already enabled output,
and attaches or detaches only for a change in presence. Host tests cover
VGA through 8K geometry, custom placement, primary preservation, mirror
viewport, unreachable windows, coordinate overflow and safe reflow.
The real QEMU VGA-to-QHD-and-back capture passes again after this change.
This layout model does not itself program a monitor or certify a
particular timing.
