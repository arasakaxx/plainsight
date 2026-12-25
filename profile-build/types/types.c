/*
 * Names the structures whose layouts the profile needs, so that compiling this
 * one file with -g, in the tree and with the configuration the shipped kernel
 * is built from, describes them. It is compiled and read, never loaded.
 */
#include <linux/cred.h>
#include <linux/dcache.h>
#include <linux/fdtable.h>
#include <linux/fs.h>
#include <linux/mm_types.h>
#include <linux/module.h>
#include <linux/net.h>
#include <linux/nsproxy.h>
#include <linux/pid.h>
#include <linux/pid_namespace.h>
#include <linux/sched.h>
#include <linux/sched/signal.h>
#include <linux/xarray.h>
#include <net/inet_hashtables.h>
#include <net/net_namespace.h>
#include <net/sock.h>
#include <net/udp.h>

struct {
	struct task_struct *task;
	struct signal_struct *signal;
	struct pid *pid;
	struct pid_namespace *pid_namespace;
	struct cred *cred;
	struct mm_struct *mm;
	struct files_struct *files;
	struct fdtable *fdtable;
	struct file *file;
	struct dentry *dentry;
	struct inode *inode;
	struct socket *socket;
	struct nsproxy *nsproxy;
	struct net *net;
	struct inet_hashinfo *hashinfo;
	struct inet_listen_hashbucket *listen;
	struct inet_ehash_bucket *bucket;
	struct udp_table *udp;
	struct udp_hslot *slot;
	struct sock *sock;
	struct module *module;
	struct xa_node *node;
	struct hlist_nulls_node *nulls;
} plainsight_types;
