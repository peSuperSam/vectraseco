use super::*;

/// The bottom levels alive now ([`live`]), their table and offsets copied into upload memory `l`
/// holds: the host addresses of both. `None` with no room.
fn give_live(l: &HostList) -> Option<(Arc<Live>, u64, u64)> {
    let live = live();
    let (table, offsets) = (&live.table, &live.offsets);
    let (table_gpu, data) = l.scratch((table.len() as u64 * 8).max(16))?;
    // SAFETY: that many bytes of upload memory the list holds; the table fits.
    unsafe { std::ptr::copy_nonoverlapping(table.as_ptr().cast::<u8>(), data, table.len() * 8) };
    let (offsets_gpu, data) = l.scratch((offsets.len() as u64 * 4).max(16))?;
    // SAFETY: as above; the offsets fit.
    unsafe {
        std::ptr::copy_nonoverlapping(offsets.as_ptr().cast::<u8>(), data, offsets.len() * 4)
    };
    Some((live, table_gpu, offsets_gpu))
}

/// [`record`] on the host list `l`; whether a pass of ours ran.
pub(super) fn record_jobs(
    ready: &Ready,
    l: &HostList,
    mut jobs: Vec<Job>,
    rehydrate: bool,
) -> bool {
    let _zone = vectraseco_tracy::zone!("ray tracing: host structure builds recorded");
    let Ok(l4) = l.list.cast::<ID3D12GraphicsCommandList4>() else {
        return false;
    };
    place_transforms(l, &mut jobs);
    if jobs.is_empty() {
        return false;
    }
    for job in &mut jobs {
        job.geom_sig = geom_signature(job.top, job.count, &job.geometries);
    }
    // An update in place of a bottom level whose full build kept its decoded indices takes them
    // ([`Kept`]) and decodes none.
    {
        let m = map_read();
        for i in 0..jobs.len() {
            let s = standing(m.as_ref(), &jobs, i);
            let kept = s
                .and_then(|s| s.indices.clone())
                .filter(|k| !jobs[i].decodes.is_empty() && k.takes(&jobs[i].decodes));
            jobs[i].kept = kept;
        }
    }
    for job in &mut jobs {
        let Some(kept) = job.kept.clone() else {
            continue;
        };
        for &(g, at, ..) in &kept.at {
            job.geometries[g].Anonymous.Triangles.IndexBuffer = at;
        }
        l.keep(&kept.resource);
        C[C_DECODES_KEPT].fetch_add(kept.at.len() as u64, Ordering::Relaxed);
    }
    // A full build of a bottom level that takes updates decodes its indices into a buffer of
    // their own, kept with the structure for those updates; the rest of the call's decoded
    // indices ([`decoded_indices`]) and positions (12 bytes a vertex) go in one buffer for the
    // call, which only the list holds.
    let index_len = |j: &Job| j.decodes.iter().map(|d| decoded_indices(d.2)).sum::<u64>();
    let keeps = |j: &Job| {
        j.kept.is_none() && !j.top && j.flags & ALLOW_UPDATE != 0 && !j.decodes.is_empty()
    };
    let keeping: u64 = jobs.iter().filter(|j| keeps(j)).map(index_len).sum();
    let kept_out = (keeping > 0)
        .then(|| {
            buffer(
                keeping,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                "ray tracing kept indices",
            )
        })
        .flatten();
    // (without that buffer, a structure's decoded indices are not kept: the call's buffer has them)
    let in_call = |j: &Job| j.kept.is_none() && !(kept_out.is_some() && keeps(j));
    let decoded: u64 = jobs
        .iter()
        .map(|j| {
            let indices = if in_call(j) { index_len(j) } else { 0 };
            indices
                + j.positions
                    .iter()
                    .map(|p| (u64::from(p.2) * 12).next_multiple_of(256))
                    .sum::<u64>()
        })
        .sum();
    let out = (decoded > 0)
        .then(|| {
            buffer(
                decoded,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                "ray tracing decoded inputs",
            )
        })
        .flatten();
    let mut passes = false;
    let mut written: Vec<ID3D12Resource> = Vec::new();
    if decoded > 0 && out.is_none() {
        // No buffer: the structures with indices or quantised positions to decode in it get none.
        jobs.retain(|j| {
            if (!in_call(j) || j.decodes.is_empty()) && j.positions.is_empty() {
                return true;
            }
            map().as_mut().and_then(|m| gone(m, j.dest));
            false
        });
    }
    // (a buffer and the next byte of it to write)
    let mut call = out.as_ref().map(|o| {
        // SAFETY: a live buffer.
        (unsafe { o.GetGPUVirtualAddress() }, 0u64)
    });
    let mut own = kept_out.as_ref().map(|o| {
        // SAFETY: a live buffer.
        (unsafe { o.GetGPUVirtualAddress() }, 0u64)
    });
    if jobs
        .iter()
        .any(|j| j.kept.is_none() && !j.decodes.is_empty())
    {
        ready.decode.bind(l);
        passes = true;
    }
    for job in &mut jobs {
        if job.kept.is_some() {
            continue;
        }
        let keep = kept_out.is_some() && keeps(job);
        let mut at_kept = Vec::new();
        for &(g, (source, bias), triangles, swap) in &job.decodes {
            let Some((base, at)) = (if keep { own.as_mut() } else { call.as_mut() }) else {
                break;
            };
            let to = *base + *at;
            // SAFETY: an open list, live buffers (the copy is held by the list).
            unsafe {
                let constants = [triangles, u32::from(swap), bias as u32, 0];
                l.list
                    .SetComputeRoot32BitConstants(0, 4, constants.as_ptr().cast(), 0);
                l.list.SetComputeRootShaderResourceView(1, source);
                l.list.SetComputeRootUnorderedAccessView(2, to);
                l.list
                    .Dispatch(triangles.div_ceil(2).div_ceil(64).max(1), 1, 1);
                job.geometries[g].Anonymous.Triangles.IndexBuffer = to;
            }
            *at += decoded_indices(triangles);
            at_kept.push((g, to, triangles, swap));
            C[C_DECODED].fetch_add(1, Ordering::Relaxed);
        }
        if keep && let Some(resource) = &kept_out {
            job.kept = Some(Arc::new(Kept {
                resource: resource.clone(),
                at: at_kept,
            }));
        }
    }
    if let Some((base, at)) = call.as_mut() {
        if jobs.iter().any(|j| !j.positions.is_empty()) {
            ready.positions.bind(l);
            passes = true;
        }
        for job in &mut jobs {
            for &(g, (source, bias), vertices, stride) in &job.positions {
                // SAFETY: an open list, live buffers (the copy is held by the list).
                unsafe {
                    let constants = [vertices, stride, bias as u32, 0];
                    l.list
                        .SetComputeRoot32BitConstants(0, 4, constants.as_ptr().cast(), 0);
                    l.list.SetComputeRootShaderResourceView(1, source);
                    l.list.SetComputeRootUnorderedAccessView(2, *base + *at);
                    l.list.Dispatch(vertices.div_ceil(64).max(1), 1, 1);
                    job.geometries[g]
                        .Anonymous
                        .Triangles
                        .VertexBuffer
                        .StartAddress = *base + *at;
                }
                *at += (u64::from(vertices) * 12).next_multiple_of(256);
                C[C_POSITIONS].fetch_add(1, Ordering::Relaxed);
                C[C_POSITION_VERTICES].fetch_add(u64::from(vertices), Ordering::Relaxed);
            }
        }
    }
    written.extend(out.into_iter().chain(kept_out));
    // Top levels: the instances with host addresses, and each instance's copy in the top
    // level's instance array. Entries stay in job-index order for the cursor below.
    type InstanceTable = (ID3D12Resource, Arc<Holds>, Arc<Copied>);
    let mut tables: Vec<(usize, InstanceTable)> = Vec::new();
    // The bottom levels' table in the list's upload memory, once for the call's top levels: none
    // of its bottom levels is in the map before the loop below them.
    let mut given: Option<(Arc<Live>, u64, u64)> = None;
    for (k, job) in jobs.iter_mut().enumerate() {
        // (an empty top level has its array too: a list recorded while it was empty binds it, and
        // may run after a build with instances)
        if job.top {
            job.array = instance_array(job);
        }
        let Some((source, bias)) = job.instances else {
            continue;
        };
        let Some(array) = job.array.clone() else {
            // No room for its instance array: the top level gets no host structure.
            continue;
        };
        let Some(out) = buffer(
            u64::from(job.count) * 64,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            "ray tracing instances",
        ) else {
            continue;
        };
        if given.is_none() {
            given = give_live(l);
        }
        let Some((live, table_gpu, offsets_gpu)) = &given else {
            continue;
        };
        let (table, holds, ranges) = (&live.table, live.holds.clone(), live.ranges.clone());
        ready.copies.instances.bind(l);
        l.hold(Box::new(array.clone()));
        #[cfg(feature = "diagnostics")]
        count_instances(&job.described, table, &live.offsets);
        let array_gpu = ready.copies.gpu + array.at;
        // SAFETY: an open list, live buffers.
        unsafe {
            let constants = [job.count, (table.len() / 2) as u32, bias, 0];
            l.list
                .SetComputeRoot32BitConstants(0, 4, constants.as_ptr().cast(), 0);
            l.list
                .SetComputeRootShaderResourceView(1, source - u64::from(bias));
            l.list.SetComputeRootShaderResourceView(2, *table_gpu);
            l.list.SetComputeRootShaderResourceView(3, *offsets_gpu);
            l.list
                .SetComputeRootUnorderedAccessView(4, out.GetGPUVirtualAddress());
            l.list.SetComputeRootUnorderedAccessView(
                5,
                ready.counts_gpu + u64::from(vectraseco_shader::emit::sites::RT_COUNTS) * 4,
            );
            l.list.SetComputeRootUnorderedAccessView(6, array_gpu);
            // The array may be written again in place: after any dispatch on this list that
            // read it.
            l.list
                .ResourceBarrier(&[uav_barrier_for(&ready.copies._pool)]);
            l.list.Dispatch(job.count.div_ceil(64), 1, 1);
        }
        l.keep(&ready.counts);
        POS[X_ARRAYS].fetch_add(1, Ordering::Relaxed);
        passes = true;
        tables.push((k, (out.clone(), holds, ranges)));
        written.push(out);
    }
    if !written.is_empty() {
        let mut barriers = Vec::with_capacity(written.len() + 2);
        barriers.push(uav_barrier_for(&ready.counts));
        barriers.push(uav_barrier_for(&ready.copies._pool));
        barriers.extend(written.iter().map(|w| {
            transition(
                w,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            )
        }));
        // SAFETY: an open list, live buffers in unordered access.
        unsafe { l.list.ResourceBarrier(&barriers) };
        for w in &written {
            l.keep(w);
        }
    }
    // The builds.
    let mut descs = Vec::new();
    // Each build's scratch: the title's (a host address) or a range of the layer's buffer (an
    // offset in it, for a rehydrate).
    // Each built structure's scratch position (Ok(title_gpu) or Err(layer_offset)),
    // scratch byte size, and destination byte size, paired with `descs`.
    let mut scratch_at: Vec<(Result<u64, u64>, u64, u64)> = Vec::new();
    let mut scratch_len = 0u64;
    // The bottom levels' copies to write (job, range).
    let mut writes: Vec<(usize, Arc<Range>)> = Vec::new();
    // A qword of the call's post-build buffer for each structure given its compacted size
    // ([`takes_size`]; one taken by a structure skipped below stays unused).
    let sized = {
        let m = map_read();
        let mut sized = 0u32;
        for i in 0..jobs.len() {
            if takes_size(
                jobs[i].flags,
                standing(m.as_ref(), &jobs, i).map(|s| s.compactable),
                !jobs[i].posts.is_empty(),
            ) {
                sized += 1;
            }
        }
        sized
    };
    let post = (sized > 0).then(|| post_build(u64::from(sized))).flatten();
    let mut slots = 0u32;
    // The top levels built (dest, buffer, address, span, holds, build_gen): the heap slots that
    // show them ([`shown_built`]), once the builds are recorded.
    #[allow(clippy::type_complexity)]
    let mut tops: Vec<(
        u64,
        ID3D12Resource,
        u64,
        Option<Arc<Span>>,
        Option<Arc<Holds>>,
        u64,
    )> = Vec::new();
    {
        let mut table_cursor = 0;
        for (k, job) in jobs.iter_mut().enumerate() {
            let instances = next_indexed(&tables, &mut table_cursor, k);
            if job.top && job.count > 0 && job.array.is_none() {
                // No room for its instance array (counted).
                map().as_mut().and_then(|m| gone(m, job.dest));
                continue;
            }
            if job.top && job.count > 0 && instances.is_none() {
                Refusal::NoCopy.count();
                map().as_mut().and_then(|m| gone(m, job.dest));
                continue;
            }
            // The structure mapped there now (its level, whether it takes updates, its size,
            // buffer and address, its range of a slab, and the flags + geometry signature it was
            // built with): the map is not locked over the host's calls below.
            // The range the title gave the structure at its address (its arena entry, or its block),
            // as found when the build was placed.
            let title_range = job.given;
            let mapped = map_read().as_ref().and_then(|m| m.get(&job.dest)).map(|s| {
                (
                    s.top,
                    s.updatable,
                    s.size,
                    // (asked for only where the build is in no block of the title's)
                    job.block
                        .is_none()
                        .then(|| (s.resource.clone(), s.lease.clone())),
                    s.gpu,
                    s.build_flags,
                    s.geom_sig,
                    s.compactable,
                )
            });
            let mut flags = job.flags;
            let geom_sig = job.geom_sig;
            let update = flags & 0x20 != 0;
            if update
                && !mapped.as_ref().is_some_and(|s| {
                    update_compatible((s.0, s.1, s.5, s.6), job.top, flags, geom_sig)
                })
            {
                C[C_UPDATE_WITHOUT].fetch_add(1, Ordering::Relaxed);
                flags &= !0x20;
            }
            // SAFETY: a live buffer.
            let instance_descs = instances.map_or(0, |t| unsafe { t.0.GetGPUVirtualAddress() });
            let inputs = host_inputs(job.top, flags, job.count, &job.geometries, instance_descs);
            let info = job.info;
            let updating = flags & 0x20 != 0;
            // An update leaves its structure as compactable as it was: a compacted one is not
            // compacted again ([`copied`]).
            let standing = mapped.as_ref().filter(|_| updating).map(|s| s.7);
            let compactable = flags & ALLOW_COMPACTION != 0 && standing.unwrap_or(true);
            let sizes = takes_size(flags, standing, !job.posts.is_empty()) && slots < sized;
            if updating && !sizes && flags & ALLOW_COMPACTION != 0 {
                C[C_UPDATE_UNSIZED].fetch_add(1, Ordering::Relaxed);
            }
            // (buffer, address, the structure's range of a slab) it is built into. One the
            // title allocated: at its destination, in its block ([`placed`]), the console's
            // structure the same bytes; an update is in place there. A rehydrate's (a prebuilt
            // structure, [`Lease`]): into the mapped one's range where that is one and large
            // enough (the console's rehydrate is in place too, at the same address), else into
            // a new range, and the mapped one's goes back when the new one replaces it.
            let placed = match &job.block {
                Some(block) => Some((block.clone(), job.dest, None)),
                None => match mapped
                    .filter(|s| s.0 == job.top && s.2 >= info.ResultDataMaxSizeInBytes)
                    .and_then(|s| s.3.map(|(resource, lease)| (resource, s.4, lease)))
                    .filter(|s| s.2.is_some())
                {
                    Some(place) => {
                        C[C_IN_PLACE].fetch_add(1, Ordering::Relaxed);
                        Some(place)
                    }
                    None => Lease::take(info.ResultDataMaxSizeInBytes)
                        .map(|l| (l.resource.clone(), l.gpu, Some(Arc::new(l)))),
                },
            };
            let mut m = map();
            let m = m.get_or_insert_with(BTreeMap::new);
            let Some((resource, gpu, lease)) = placed else {
                gone(m, job.dest);
                continue;
            };
            // The structure there until this one takes its place below.
            let there = m.get(&job.dest);
            // The bytes the build writes (an update: the standing structure's; else the full
            // build's) must fit the range the title gave it, and in a reserved block the span taken
            // at the call ([`built`]). An update the structure there no longer takes is a full build
            // here, larger than a compacted structure's range: it is refused as a structure larger
            // than its range. (The check was made for spans alone; under Wine on NVIDIA
            // VSECO_WINE_NO_SPARSE makes structure memory whole buffers with no span, and such a full
            // build wrote into the structures after it, which the next top-level build read as
            // garbage: Xid 13 at an address no allocation had, or Xid 109.)
            {
                let full = info.ResultDataMaxSizeInBytes;
                let writes = if updating {
                    there.map_or(full, |s| s.size)
                } else {
                    full
                };
                let room = match (&job.span, title_range) {
                    (Some((_, spanned)), Some(range)) => (*spanned).min(range),
                    (Some((_, spanned)), None) => *spanned,
                    (None, Some(range)) => range,
                    (None, None) => u64::MAX,
                };
                if writes > room {
                    C[C_LARGER].fetch_add(1, Ordering::Relaxed);
                    static SAID: std::sync::atomic::AtomicU32 =
                        std::sync::atomic::AtomicU32::new(0);
                    if SAID.fetch_add(1, Ordering::Relaxed) < 16 {
                        tracing::warn!(
                            at = format_args!("{:#x}", job.dest),
                            writes,
                            room,
                            update_asked = job.flags & 0x20 != 0,
                            updating,
                            "host ray tracing: a build larger than the range the title gave the structure; refused \
                             (an update made a full build; the first 16 are said)"
                        );
                    }
                    gone(m, job.dest);
                    continue;
                }
            }
            let need = if updating {
                info.UpdateScratchDataSizeInBytes
            } else {
                info.ScratchDataSizeInBytes
            };
            let scratch_pos = match job.scratch {
                // (an update the layer makes a full build needs the full build's scratch, more
                // than the title gave it)
                Some((_, range)) if need > range => {
                    C[C_SCRATCH_SHORT].fetch_add(1, Ordering::Relaxed);
                    gone(m, job.dest);
                    continue;
                }
                Some((at, _)) => Ok(at),
                None => {
                    let offset = scratch_len;
                    scratch_len += need.max(1).next_multiple_of(256);
                    Err(offset)
                }
            };
            // (a range of a slab keeps its size; an update keeps the structure's)
            let size = match &lease {
                Some(l) => l.len,
                None if updating => there.map_or(info.ResultDataMaxSizeInBytes, |s| s.size),
                None => info.ResultDataMaxSizeInBytes,
            };
            scratch_at.push((scratch_pos, need.max(1), size.max(1)));
            l.keep(&resource);
            let span = job.span.as_ref().map(|s| s.0.clone());
            keep_span(l, &span);
            // (a prebuilt structure's range: not handed out again before this list has run,
            // should its memory be taken back first)
            if let Some(lease) = &lease {
                l.hold(Box::new(lease.clone()));
            }
            let holds = instances.map(|t| t.1.clone());
            if let Some(h) = &holds {
                keep_holds(l, h);
            }
            let ranges = instances.map(|t| t.2.clone());
            if let Some(r) = &ranges {
                l.hold(Box::new(r.clone()));
            }
            // A bottom level's copy: in its own range again where its structure is built in
            // place (an update always is) and the range is large enough, else in a new one. A
            // top level built before keeps the range it was built with, so a structure built
            // in place whose copy moved is read through its old copy until the next top-level
            // build: positions of before, bounded by that copy's own counts.
            let range = if job.top {
                job.array.clone()
            } else {
                let (len, triangles) = copy_len(&job.geometries);
                let own = there
                    .filter(|s| s.gpu == gpu)
                    .and_then(|s| s.range.clone())
                    .filter(|r| r.len >= len);
                let range = if triangles == 0 {
                    None
                } else if let Some(own) = own {
                    POS[X_IN_PLACE].fetch_add(1, Ordering::Relaxed);
                    Some(own)
                } else {
                    allocate(len, triangles, false)
                };
                if let Some(r) = &range {
                    writes.push((k, r.clone()));
                }
                range
            };
            // Its compacted size's qword.
            let slot = post.as_ref().filter(|_| sizes).map(|p| {
                slots += 1;
                (p.clone(), slots - 1)
            });
            let at = slot.as_ref().map(|s| s.1);
            let build_gen = BUILD_GEN.fetch_add(1, Ordering::Relaxed);
            let (prev_holds, prev_span) = if job.top {
                there
                    .filter(|s| s.top && s.gpu == gpu)
                    .map_or((None, None), |s| (s.holds.clone(), s.span.clone()))
            } else {
                (None, None)
            };
            if job.top {
                tops.push((
                    job.dest,
                    resource.clone(),
                    gpu,
                    span.clone(),
                    holds.clone(),
                    build_gen,
                ));
            }
            // (an update keeps the full build's qword of the structure it updates, and its own
            // is its newest update's, [`Structure::compacted_size`])
            if updating && there.is_some_and(Structure::resized) {
                C[C_UPDATE_RESIZED].fetch_add(1, Ordering::Relaxed);
            }
            let (compacted, updated) = if updating {
                (there.and_then(|s| s.compacted.clone()), slot)
            } else {
                (slot, None)
            };
            if let Some(old) = put(
                m,
                job.dest,
                Structure {
                    resource,
                    gpu,
                    size,
                    lease,
                    span,
                    top: job.top,
                    updatable: flags & 0x1 != 0,
                    build_flags: flags & !0x20,
                    geom_sig,
                    holds,
                    prev_holds,
                    prev_span,
                    build_gen,
                    range,
                    ranges,
                    compactable,
                    compacted,
                    updated,
                    indices: job.kept.clone(),
                },
            ) {
                l.hold(Box::new(old));
            }
            descs.push((
                D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
                    DestAccelerationStructureData: gpu,
                    Inputs: inputs,
                    SourceAccelerationStructureData: if updating { gpu } else { 0 },
                    ScratchAccelerationStructureData: 0,
                },
                k,
                at,
            ));
            let counter = match (rehydrate, job.top, updating) {
                (true, ..) => C_REHYDRATES,
                (_, true, _) => C_TOPS,
                (_, _, true) => C_UPDATES,
                _ => C_BUILDS,
            };
            C[counter].fetch_add(1, Ordering::Relaxed);
            #[cfg(feature = "diagnostics")]
            if job.top {
                let described = Arc::new(std::mem::take(&mut job.described));
                with(&TOPS, |m| {
                    let builds = m.entry(job.dest).or_default();
                    builds.push_front(described);
                    builds.truncate(KEPT_BUILDS);
                });
            } else {
                let how = match (rehydrate, updating, job.flags & 0x20 != 0) {
                    (true, ..) => "rehydrated",
                    (_, true, _) => "updated",
                    (_, false, true) => "built (an update without a structure)",
                    _ => "built",
                };
                let geometries = job
                    .geometries
                    .iter()
                    .enumerate()
                    .map(|(g, d)| {
                        // SAFETY: triangle descriptions (`geometry` makes only those).
                        let t = unsafe { d.Anonymous.Triangles };
                        Geometry {
                            vertex_format: t.VertexFormat.0 as u32,
                            stride: t.VertexBuffer.StrideInBytes,
                            vertices: t.VertexCount,
                            index_format: t.IndexFormat.0 as u32,
                            indices: t.IndexCount,
                            transform: t.Transform3x4 != 0,
                            packed: job.decodes.iter().any(|x| x.0 == g),
                            quantised: job.positions.iter().any(|x| x.0 == g),
                            opaque: d.Flags.0 & 1 != 0,
                            source: job.sources[g],
                        }
                    })
                    .collect();
                with(&MADE, |m| {
                    m.insert(
                        job.dest,
                        Made {
                            how: how.to_owned(),
                            geometries,
                        },
                    )
                });
            }
        }
    }
    if descs.is_empty() {
        return passes;
    }
    // The layer's scratch, for a rehydrate call's builds.
    SCRATCH_MOST.fetch_max(scratch_len, Ordering::Relaxed);
    let scratch = if scratch_len == 0 {
        None
    } else {
        let Some(scratch) = buffer(
            scratch_len,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            "ray tracing scratch",
        ) else {
            // The structures stay mapped but unbuilt this time: they are taken out.
            let mut m = map();
            for (_, k, _) in &descs {
                m.as_mut().and_then(|m| gone(m, jobs[*k].dest));
            }
            return passes;
        };
        Some(scratch)
    };
    // SAFETY: a live buffer.
    let base = scratch
        .as_ref()
        .map_or(0, |s| unsafe { s.GetGPUVirtualAddress() });
    // One barrier for the builds and the copies of the positions: both read what shaders
    // wrote earlier on this list (skinned vertices), and a copy written again in place may
    // have been read by a dispatch before it.
    let mut before = vec![uav_barrier()];
    if let Some(p) = &post {
        before.push(transition(
            &p.resource,
            D3D12_RESOURCE_STATE_COMMON,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        ));
    }
    // SAFETY: an open list; the post-build buffer is new, in the common state.
    unsafe { l4.ResourceBarrier(&before) };
    l.note_rt_write();
    l.used_layer("[layer: host ray-tracing builds]");
    // The copies of the positions, from what the builds read.
    if !writes.is_empty() {
        write_copies(&ready.copies, l, &jobs, &writes);
        passes = true;
    }
    crate::cardzones::own(l, "layer: ray-tracing structure builds");
    // SAFETY: an open list; the structures, scratch and inputs live while the list holds
    // them; the geometry descriptions live through the calls.
    unsafe {
        // (the post-build buffer's GPU address: a live buffer)
        let post_gpu = post
            .as_ref()
            .map_or(0, |p| p.resource.GetGPUVirtualAddress());
        // Track scratch and destination intervals written since the last UAV barrier in this
        // batch. When the title supplies overlapping scratch ranges (or two builds in one batch
        // target overlapping destinations), insert a UAV barrier so back-to-back AS builds do not
        // race on shared scratch or BVH memory. Disjoint builds emit zero extra barriers.
        let mut active_scratch: Vec<(u64, u64)> = Vec::new();
        let mut active_dest: Vec<(u64, u64)> = Vec::new();
        for ((desc, _, slot), &(at, need, dest_size)) in descs.iter_mut().zip(&scratch_at) {
            let s_addr = match at {
                Ok(title) => title,
                Err(offset) => base + offset,
            };
            let s_range = (s_addr, s_addr.saturating_add(need));
            let d_addr = desc.DestAccelerationStructureData;
            let d_range = (d_addr, d_addr.saturating_add(dest_size));
            if batch_needs_barrier(&mut active_scratch, &mut active_dest, s_range, d_range) {
                l4.ResourceBarrier(&[uav_barrier()]);
            }
            desc.ScratchAccelerationStructureData = s_addr;
            let info = slot.map(
                |s| D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_DESC {
                    DestBuffer: post_gpu + 8 * u64::from(s),
                    InfoType: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_COMPACTED_SIZE,
                },
            );
            l4.BuildRaytracingAccelerationStructure(desc, info.as_ref().map(std::slice::from_ref));
        }
        l4.ResourceBarrier(&[uav_barrier()]);
    }
    for (dest, resource, gpu, span, holds, build_gen) in &tops {
        shown_built(l, *dest, resource, *gpu, span, holds, *build_gen);
    }
    give_sizes(l, post.as_ref(), &jobs, &descs);
    if let Some(scratch) = &scratch {
        l.keep(scratch);
    }
    drop(jobs);
    passes
}

/// D3D12's (and the title's build descriptions') AS build flags.
pub(super) const ALLOW_UPDATE: u32 =
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_ALLOW_UPDATE.0 as u32;
pub(super) const ALLOW_COMPACTION: u32 =
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_ALLOW_COMPACTION.0 as u32;
pub(super) const PREFER_FAST_TRACE: u32 =
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE.0 as u32;
pub(super) const PREFER_FAST_BUILD: u32 =
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_BUILD.0 as u32;
pub(super) const PERFORM_UPDATE: u32 =
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PERFORM_UPDATE.0 as u32;

/// Normalizes title AS build flags for host D3D12: static / non-updating BLASes
/// (including rehydrated world geometry) use `PREFER_FAST_TRACE` (clearing
/// `PREFER_FAST_BUILD`, as D3D12 forbids combining the two), while TLASes and
/// `ALLOW_UPDATE` / `PERFORM_UPDATE` dynamic BLASes keep their original flags.
///
/// Applied uniformly in `header()` (shared by `prebuild()`, `built()`, and
/// `rehydrated()`) and after stripping `PERFORM_UPDATE` in `rehydrated()`, so
/// prebuild sizes and actual builds always agree.
pub(super) fn effective_build_flags(top: bool, flags: u32) -> u32 {
    let mut f = flags & 0x3F;
    if !top && (f & (ALLOW_UPDATE | PERFORM_UPDATE)) == 0 {
        f = (f & !PREFER_FAST_BUILD) | PREFER_FAST_TRACE;
        debug_assert!(f & (PREFER_FAST_TRACE | PREFER_FAST_BUILD) == PREFER_FAST_TRACE);
    }
    f
}

/// A [`PostBuild`] of `qwords` qwords, zeroed; `None` (counted: no buffer) when it cannot be
/// made, and then the call's structures have no compacted size.
fn post_build(qwords: u64) -> Option<Arc<PostBuild>> {
    let (resource, data) = host()?
        .shared_scratch(crate::hostmem::Pool::RayTracing, qwords * 8)
        .or_else(|| {
            C[C_NO_MEMORY].fetch_add(1, Ordering::Relaxed);
            None
        })?;
    crate::host::name(&resource, || "host ray tracing: compacted sizes".into());
    // SAFETY: the mapping of a buffer of that many bytes.
    unsafe { std::ptr::write_bytes(data, 0, qwords as usize * 8) };
    Some(Arc::new(PostBuild { resource, data }))
}

/// After the builds of [`record_jobs`] on `l` (their post-build information
/// written into `post`, in unordered access), each title ask for a compacted size of a
/// structure built here is answered: the qword copied from `post` into the host copy of the
/// title's destination, declared written, so that the layer puts it back into title memory
/// after the submission, where the title reads it (`gbuf_readback_size_qword_then_alloc_q`,
/// two BVH frames later). As a title copy into that memory is (`list.rs` `copy_owned`): a
/// buffer object there leaves its class first; a destination whose copy is the GPU's own
/// memory, or that has no copy, is not answered (counted).
fn give_sizes(
    l: &HostList,
    post: Option<&Arc<PostBuild>>,
    jobs: &[Job],
    descs: &[(
        D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC,
        usize,
        Option<u32>,
    )],
) {
    if let Some(post) = post {
        // SAFETY: an open list; the buffer was written by this list's builds.
        unsafe {
            l.list.ResourceBarrier(&[
                transition(
                    &post.resource,
                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                    D3D12_RESOURCE_STATE_COPY_SOURCE,
                ),
                uav_barrier(),
            ]);
        }
        l.keep(&post.resource);
    }
    for (_, k, slot) in descs {
        let job = &jobs[*k];
        if job.posts.is_empty() {
            continue;
        }
        let (Some(post), Some(slot)) = (post, slot) else {
            // Built without ALLOW_COMPACTION, or the call's post-build buffer could not be
            // made.
            let why = if job.flags & ALLOW_COMPACTION == 0 {
                C_POST_UNFLAGGED
            } else {
                C_POST_NO_BUFFER
            };
            C[why].fetch_add(job.posts.len() as u64, Ordering::Relaxed);
            continue;
        };
        for &dest in &job.posts {
            // At a piece's address (`crate::pieces`): not memory; refused.
            if crate::pieces::holds(dest, 8) {
                crate::pieces::refused(crate::pieces::Refused::PostBuild, dest, 8);
                continue;
            }
            crate::bufobj::destination(dest as usize, 8);
            // The destination is a slot of the title's staging buffer, memory the GPU owns
            // (the write-combined heap): the size is stored there when the list has run, and
            // the slot remembers its answer for the title's own copy of it into the entry's
            // readback buffer ([`size_copied`]), which is what its CPU reads.
            if crate::regions::owned(dest as usize, 8) {
                let from = post.data as usize + 8 * *slot as usize;
                l.defer_write(dest as *mut u8, crate::queue::Written::Mapped(from), 8);
                SLOTS
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(dest, (post.clone(), from));
                continue;
            }
            let Some(copy) = crate::shadow::find(dest, 8)
                .filter(|c| c.left(dest) >= 8 && !c.owned() && !c.uploaded())
            else {
                C[C_POST_NO_COPY].fetch_add(1, Ordering::Relaxed);
                continue;
            };
            copy.refresh(l, dest, 8, Ask::sized(Who::RtRange, 8));
            copy.gpu_writes(l, dest, 8);
            // SAFETY: an open list; both buffers live while the list holds them (the copy is
            // kept by its refresh).
            unsafe {
                l.list.CopyBufferRegion(
                    &copy.buffer,
                    copy.offset(dest),
                    &post.resource,
                    8 * u64::from(*slot),
                    8,
                )
            };
            C[C_POST_GIVEN].fetch_add(1, Ordering::Relaxed);
        }
    }
    // SAFETY: an open list.
    unsafe { l.list.ResourceBarrier(&[uav_barrier()]) };
}

/// Thread groups a pass of ours dispatches at most in x; its threads step by the threads
/// dispatched (D3D12's limit is 65535).
pub(super) const MOST_GROUPS: u32 = 65535;

/// The instance counts the title asked top-level sizes for ([`prebuild`]): the host's size to
/// the largest count answered with it. The title sizes a top level's memory once, by a
/// prebuild of its capacity (`xmem_bvh_tlas_prebuild`), and builds any count up to that there.
static TOP_ASKS: Mutex<BTreeMap<u64, u32>> = Mutex::new(BTreeMap::new());

pub(super) fn top_asks() -> std::sync::MutexGuard<'static, BTreeMap<u64, u32>> {
    TOP_ASKS.lock().unwrap_or_else(|e| e.into_inner())
}

/// The top levels' instance arrays by the structure's name, from its first build until the
/// title gives the memory at that name back ([`arrays_end`]). Taken with no other lock of this
/// module held but the pool's inside it.
static ARRAYS: Mutex<BTreeMap<u64, Arc<Range>>> = Mutex::new(BTreeMap::new());

fn arrays() -> std::sync::MutexGuard<'static, BTreeMap<u64, Arc<Range>>> {
    ARRAYS.lock().unwrap_or_else(|e| e.into_inner())
}

/// The title gives `len` bytes of structure memory at `at` back: the instance arrays of the
/// top levels named there go (a list or record that holds one keeps it until it is reset or
/// replaced).
pub(super) fn arrays_end(at: u64, len: u64) {
    let ended: Vec<Arc<Range>> = {
        let mut a = arrays();
        let names: Vec<u64> = a.range(at..at + len.max(1)).map(|(&n, _)| n).collect();
        names.into_iter().filter_map(|n| a.remove(&n)).collect()
    };
    drop(ended);
}

/// The range of top-level `job`'s instance array: one for the structure's name, at one place
/// from its first build on. The structure is built in place at its name, so a list recorded
/// before a build and run after it traces the new structure: the array it bound when it was
/// recorded ([`structure`]) must be the one that build writes, in the same list order. So the
/// array is made for every count the title can build there: the largest count it asked a
/// top-level size for that fits the range it gave the structure ([`TOP_ASKS`]: its capacity),
/// and no less than this build's. A build of more instances than the array holds gets a new
/// one at another place (counted: must be 0; a list recorded before then reads the old one,
/// which is short of the new structure's instances). `None` when the pool has no room
/// (counted): the top level gets no host structure.
fn instance_array(job: &Job) -> Option<Arc<Range>> {
    let len = u64::from(job.count) * 4;
    if let Some(r) = arrays().get(&job.dest).filter(|r| r.len >= len) {
        return Some(r.clone());
    }
    // (the title's arena entries take a lock of its own: with none of ours held)
    let given = job
        .given
        .unwrap_or_else(|| range_at(job.dest).map_or(0, |r| r.1));
    let most = top_asks()
        .range(..=given)
        .map(|(_, &count)| count)
        .max()
        .unwrap_or(0);
    let made = allocate(u64::from(most.max(job.count)) * 4, 0, true);
    match &made {
        Some(r) => {
            if arrays().insert(job.dest, r.clone()).is_some() {
                POS[X_ARRAYS_MOVED].fetch_add(1, Ordering::Relaxed);
            }
        }
        None => {
            map().as_mut().and_then(|m| gone(m, job.dest));
        }
    }
    made
}

/// Records [`TRIANGLES`] for each bottom level of `writes` (its job in `jobs`, its range):
/// one dispatch a geometry, from the geometry descriptions as the build takes them (the
/// decoded indices and positions in place of the console's formats).
fn write_copies(copies: &Copies, l: &HostList, jobs: &[Job], writes: &[(usize, Arc<Range>)]) {
    l.used_layer("[layer: position copies]");
    crate::cardzones::own(l, "layer: position copies for the builds");
    copies.triangles.bind(l);
    let align = |a: u64| (a & !15, (a & 15) as u32);
    for (k, range) in writes {
        let job = &jobs[*k];
        let geometries = job.geometries.len() as u32;
        let mut first = 0u32;
        for (g, d) in job.geometries.iter().enumerate() {
            let triangles = triangles_of(d);
            // SAFETY: triangle descriptions (`geometry` makes only those).
            let t = unsafe { d.Anonymous.Triangles };
            let index_size = match t.IndexFormat {
                DXGI_FORMAT_R16_UINT => 2,
                DXGI_FORMAT_R32_UINT => 4,
                _ => 0,
            };
            // (a view nothing reads, where a geometry has no such buffer: the vertices', or the
            // pool's)
            let any = if t.VertexBuffer.StartAddress != 0 {
                t.VertexBuffer.StartAddress
            } else {
                copies.gpu
            };
            let (vb, vbias) = align(any);
            let (ib, ibias) = align(if index_size != 0 && t.IndexBuffer != 0 {
                t.IndexBuffer
            } else {
                any
            });
            let (tf, tbias) = align(if t.Transform3x4 != 0 {
                t.Transform3x4
            } else {
                any
            });
            let groups = triangles.div_ceil(64).clamp(1, MOST_GROUPS);
            let constants = [
                triangles,
                first,
                g as u32,
                geometries,
                t.VertexFormat.0 as u32,
                t.VertexBuffer.StrideInBytes as u32,
                t.VertexCount,
                vbias,
                index_size,
                ibias,
                u32::from(t.Transform3x4 != 0),
                tbias,
                groups * 64,
                0,
                0,
                0,
            ];
            // SAFETY: an open list; the inputs live while the list holds them (their copies, the
            // call's decode buffer), the pool as long as the process.
            unsafe {
                l.list.SetComputeRoot32BitConstants(
                    0,
                    constants.len() as u32,
                    constants.as_ptr().cast(),
                    0,
                );
                l.list.SetComputeRootShaderResourceView(1, vb);
                l.list.SetComputeRootShaderResourceView(2, ib);
                l.list.SetComputeRootShaderResourceView(3, tf);
                l.list
                    .SetComputeRootUnorderedAccessView(4, copies.gpu + range.at);
                l.list.Dispatch(groups, 1, 1);
            }
            first += triangles;
        }
        l.hold(Box::new(range.clone()));
        POS[X_WRITTEN].fetch_add(1, Ordering::Relaxed);
        POS[X_TRIANGLES].fetch_add(u64::from(first), Ordering::Relaxed);
    }
}

/// Counts (diagnostics) the instances of a top-level build (`described`, as the call read them)
/// whose bottom level has a copy, and those whose bottom level has a host structure without
/// one, by the instance pass's table of (title, host) pairs and the copies' offsets beside it;
/// and those that name no host structure at an address whose structure ended with its memory
/// ([`ENDED`]).
#[cfg(feature = "diagnostics")]
fn count_instances(described: &[[u32; 16]], table: &[u64], offsets: &[u32]) {
    let (mut with, mut without) = (0u64, 0u64);
    let mut unnamed: Vec<u64> = Vec::new();
    for d in described {
        let bottom = u64::from(d[14]) | u64::from(d[15]) << 32;
        if bottom == 0 {
            continue;
        }
        // (the table's title addresses are sorted, as the pass searches them)
        let (mut lo, mut hi) = (0, offsets.len());
        while lo < hi {
            let mid = (lo + hi) / 2;
            if table[2 * mid] < bottom {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        if lo < offsets.len() && table[2 * lo] == bottom {
            if offsets[lo] != NONE {
                with += 1;
            } else {
                without += 1;
            }
        } else {
            unnamed.push(bottom);
        }
    }
    POS[X_WITH].fetch_add(with, Ordering::Relaxed);
    POS[X_WITHOUT].fetch_add(without, Ordering::Relaxed);
    if !unnamed.is_empty() {
        let n = self::with(&ENDED, |e| {
            unnamed.iter().filter(|a| e.contains_key(a)).count()
        });
        C[C_NAMED_ENDED].fetch_add(n as u64, Ordering::Relaxed);
    }
}

#[inline]
fn ranges_overlap((a0, a1): (u64, u64), (b0, b1): (u64, u64)) -> bool {
    a0 < b1 && b0 < a1
}

/// Returns `true` when the next acceleration-structure build in a batch overlaps any scratch or
/// destination interval written since the previous UAV barrier, resetting the active sets to this
/// build so callers emit a `uav_barrier()` before recording it.
pub(super) fn batch_needs_barrier(
    active_scratch: &mut Vec<(u64, u64)>,
    active_dest: &mut Vec<(u64, u64)>,
    scratch: (u64, u64),
    dest: (u64, u64),
) -> bool {
    let overlaps = active_scratch.iter().any(|&r| ranges_overlap(scratch, r))
        || active_dest.iter().any(|&r| ranges_overlap(dest, r));
    if overlaps {
        active_scratch.clear();
        active_dest.clear();
    }
    active_scratch.push(scratch);
    active_dest.push(dest);
    overlaps
}

/// Checks whether an existing structure `(top, updatable, build_flags, geom_sig)` can legally be
/// updated in place with `PERFORM_UPDATE` (`flags` and `geom_sig`).
///
/// D3D12 and Vulkan (`VK_BUILD_ACCELERATION_STRUCTURE_MODE_UPDATE_KHR`, including
/// `VUID-vkCmdBuildAccelerationStructuresKHR-primitiveCount-03769`) require the non-update build
/// flags, level, geometry count/types/flags/formats/counts, transform presence, and primitive or
/// instance counts to match the original build.
#[inline]
pub(super) fn update_compatible(
    existing: (bool, bool, u32, u64),
    top: bool,
    flags: u32,
    geom_sig: u64,
) -> bool {
    existing.0 == top && existing.1 && existing.2 == (flags & !0x20) && existing.3 == geom_sig
}

/// The structure each of `jobs` updates in place, from map `m` before the call records them:
/// the one at an update's destination that takes it ([`update_compatible`]). `None` for a full
/// build, and for a job whose destination an earlier job of the call builds again (that one's
/// structure is not made yet).
fn standing<'a>(
    m: Option<&'a BTreeMap<u64, Structure>>,
    jobs: &[Job],
    index: usize,
) -> Option<&'a Structure> {
    let j = jobs.get(index)?;
    if j.flags & 0x20 == 0 || jobs[..index].iter().any(|earlier| earlier.dest == j.dest) {
        return None;
    }
    let s = m?.get(&j.dest)?;
    update_compatible(
        (s.top, s.updatable, s.build_flags, s.geom_sig),
        j.top,
        j.flags,
        j.geom_sig,
    )
    .then_some(s)
}

/// Whether a build with `flags` writes its compacted size (D3D12 post-build information) into
/// a qword of the call's [`PostBuild`]: built with `ALLOW_COMPACTION`, and, for an update
/// (`standing`: whether the structure it updates may still be compacted), only while that
/// structure may be compacted, whose copy reads its newest size ([`Structure::compacted_size`]),
/// or where the title asks. A compacted structure the title updates every frame asks for
/// nothing: each size it wrote was a query and a copy on the card for no reader.
pub(super) fn takes_size(flags: u32, standing: Option<bool>, asked: bool) -> bool {
    flags & ALLOW_COMPACTION != 0 && (standing.unwrap_or(true) || asked)
}

/// Stable signature of an RT structure's geometry/instance layout for validating in-place
/// `PERFORM_UPDATE` compatibility.
pub(super) fn geom_signature(
    top: bool,
    count: u32,
    geometries: &[D3D12_RAYTRACING_GEOMETRY_DESC],
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    top.hash(&mut h);
    count.hash(&mut h);
    if !top {
        geometries.len().hash(&mut h);
        for d in geometries {
            d.Type.0.hash(&mut h);
            d.Flags.0.hash(&mut h);
            if d.Type == D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES {
                // SAFETY: `d.Type` is `D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES`.
                let t = unsafe { d.Anonymous.Triangles };
                t.VertexFormat.0.hash(&mut h);
                t.VertexCount.hash(&mut h);
                t.IndexFormat.0.hash(&mut h);
                t.IndexCount.hash(&mut h);
                (t.Transform3x4 != 0).hash(&mut h);
            } else if d.Type == D3D12_RAYTRACING_GEOMETRY_TYPE_PROCEDURAL_PRIMITIVE_AABBS {
                // SAFETY: `d.Type` is `D3D12_RAYTRACING_GEOMETRY_TYPE_PROCEDURAL_PRIMITIVE_AABBS`.
                let a = unsafe { d.Anonymous.AABBs };
                a.AABBCount.hash(&mut h);
            }
        }
    }
    h.finish()
}

fn uav_barrier() -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER {
                pResource: std::mem::ManuallyDrop::new(None),
            }),
        },
    }
}

pub(super) fn uav_barrier_for(resource: &ID3D12Resource) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER {
                // SAFETY: borrowed pointer; barrier does not release it (same as host::transition).
                pResource: unsafe { std::mem::transmute_copy(resource) },
            }),
        },
    }
}

/// Deduplicated resources that need a UAV barrier ahead of
/// `CopyRaytracingAccelerationStructure` and its accompanying positions-pool
/// copy dispatch in [`copied`]: always `from`, `dest` when distinct from `from`
/// (ordering against prior reads/writes to a reused destination buffer on the
/// same list), and `pool` when the positions copy dispatch runs (RAW/WAR on
/// `ready.copies._pool`).
pub(super) fn pre_copy_uav_targets<T: Copy + Eq>(
    from: T,
    dest: T,
    pool: Option<T>,
) -> ([T; 3], usize) {
    let mut out = [from; 3];
    let mut len = 1;
    if dest != from {
        out[len] = dest;
        len += 1;
    }
    if let Some(p) = pool
        && !out[..len].contains(&p)
    {
        out[len] = p;
        len += 1;
    }
    (out, len)
}
