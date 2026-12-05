import unittest
from control import agent_rows
from display_plan import TitlePager
from render import title_pages


class ProductStateTests(unittest.TestCase):
    def test_history_is_collapsed_even_when_it_has_records(self):
        payload = {'sessions':[{'id':'old','source':'grok','state':'working','metadata_only':True}],
                   'source_status':[{'id':'grok','name':'Grok Bot','capability':'metadata','status':'readable'}]}
        row=agent_rows(payload)[0]
        self.assertFalse(row['active'])
        self.assertEqual(row['active_session_count'],0)
        self.assertEqual(row['status'],'仅记录')

    def test_desktop_keeps_more_than_six_sessions(self):
        payload={'sessions':[{'id':str(n),'source':'codex','state':'working','title':'任务 '+str(n)} for n in range(8)],
                 'source_status':[{'id':'codex','name':'Codex','capability':'lifecycle','status':'readable'}]}
        row=agent_rows(payload)[0]
        self.assertTrue(row['active'])
        self.assertEqual(len(row['sessions']),8)
        self.assertEqual(row['active_session_count'],8)

    def test_long_title_keeps_all_characters_at_fixed_size(self):
        text='核对设备休眠之后的离线状态并且保留全部原始会话标题内容'*8
        self.assertEqual(''.join(line for page in title_pages(text) for line in page),text)
        self.assertGreater(len(title_pages(text)),1)

    def test_title_page_advances_only_after_ack_and_full_carousel_cycle(self):
        pager=TitlePager()
        pages=[{'source':'codex','session_id':str(n),'title':'这是需要分页的很长的会话名称'*5} for n in range(6)]
        self.assertEqual(pager.apply(pages,0,True)[0]['title_page'],0)
        self.assertEqual(pager.apply(pages,100,True)[0]['title_page'],0)
        shown=pager.apply(pages,100,True); pager.displayed(shown,100)
        self.assertEqual(pager.apply(pages,120,True)[0]['title_page'],0)
        self.assertEqual(pager.apply(pages,132,True)[0]['title_page'],0)
        self.assertEqual(pager.apply(pages,283,True)[0]['title_page'],1)


if __name__=='__main__': unittest.main()
